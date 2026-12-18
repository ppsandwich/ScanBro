//! Unified Stage 1 Machine-Vision Camera Control Policy (Bidirectional `CameraDirective` API).
//!
//! Keeps all exposure, anti-glare bracketing, macro-lens switching, focus-sweep anti-hunting,
//! adaptive low-glare torch, and coaching-cue decisions unified in pure Rust across iOS & Android.

use scanbro_types::{CameraDirective, CameraTelemetry, CoachingCue, Obb};

/// Live per-frame engine signal observations fed into the camera controller.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameObservations {
    pub img_width: u32,
    pub img_height: u32,
    pub primary_obb: Option<Obb>,
    pub glare_ratio: f32,
    pub blur_sigma_px: f32,
    pub estimated_x_dim_px: f32,
    pub decoded_this_frame: bool,
    /// How long the primary barcode has been continuously tracked without decoding (ms).
    pub tracked_undecoded_ms: u64,
    /// Inter-frame OBB centroid velocity (pixels/frame) as a handshake/motion proxy.
    pub obb_motion_px: f32,
    /// Whether luma contrast was weak enough to warrant RGB/PCA chroma inspection.
    pub weak_luma_contrast: bool,
}

/// Stateful controller producing throttled, hysteresis-stabilized `CameraDirective`s.
#[derive(Debug, Clone)]
pub struct CameraPolicyController {
    last_focus_sweep_ms: Option<u64>,
    low_light_since_ms: Option<u64>,
    active_torch_level: f32,
    bracket_active: bool,
}

impl Default for CameraPolicyController {
    fn default() -> Self {
        Self {
            last_focus_sweep_ms: None,
            low_light_since_ms: None,
            active_torch_level: 0.0,
            bracket_active: false,
        }
    }
}

impl CameraPolicyController {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn compute_directive(
        &mut self,
        telemetry: &CameraTelemetry,
        obs: &FrameObservations,
    ) -> CameraDirective {
        let mut dir = CameraDirective::default();

        // 1. Motion-Freeze Exposure Policy (Shutter over ISO):
        // Clamp shutter to <= 1/250s (4 ms), relaxing to 1/125s (8 ms) only in extreme darkness.
        dir.max_exposure_ns = Some(if telemetry.mean_luma < 0.10 {
            8_000_000
        } else {
            4_000_000
        });

        // 2. Targeted Hardware AE/AF ROI on primary tracked barcode
        if let Some(obb) = obs.primary_obb {
            let roi = obb.normalized_aabb(obs.img_width, obs.img_height);
            dir.ae_af_roi = Some(roi);

            // Request RGB ROI if luma contrast is weak (e.g., red bars on white)
            if obs.weak_luma_contrast {
                dir.request_rgb_roi = Some(roi);
            }
        }

        // 3. Specular Glare Detector & Anti-Glare Exposure Bracketing
        if obs.glare_ratio > 0.08 {
            let bias = if obs.glare_ratio > 0.20 { -1.5 } else { -1.0 };
            dir.exposure_bias_ev = Some(bias);
            dir.bracket_alternate_ev = true;
            self.bracket_active = true;
        } else if self.bracket_active && obs.glare_ratio < 0.03 {
            dir.exposure_bias_ev = Some(0.0);
            dir.bracket_alternate_ev = false;
            self.bracket_active = false;
        }

        // 4. Nyquist Resolution Protection (request 4K / high-res crop if X-dim < 2.0 px)
        if obs.estimated_x_dim_px > 0.1 && obs.estimated_x_dim_px < 2.0 {
            dir.request_high_res_crop = true;
        }

        // 5. Intelligent Macro Lens Orchestration
        if telemetry.has_macro_lens {
            let too_close_for_wide = match (
                telemetry.focus_distance_m,
                telemetry.wide_min_focus_distance_m,
            ) {
                (Some(d), Some(min_d)) => d <= min_d * 1.15,
                _ => false,
            };
            let dense_and_blurry = obs.primary_obb.is_some()
                && !obs.decoded_this_frame
                && obs.blur_sigma_px > 1.8
                && obs.estimated_x_dim_px > 0.1
                && obs.estimated_x_dim_px < 2.4;

            if !telemetry.is_macro_active && (too_close_for_wide || dense_and_blurry) {
                dir.prefer_macro_lens = Some(true);
            } else if telemetry.is_macro_active
                && telemetry.focus_distance_m.is_some_and(|d| d > 0.35)
            {
                dir.prefer_macro_lens = Some(false);
            }
        }

        // 6. Anti-Hunt Active Focus Sweep (throttled with 1500 ms actuator cooldown)
        if obs.primary_obb.is_some()
            && !obs.decoded_this_frame
            && obs.tracked_undecoded_ms >= 250
            && obs.blur_sigma_px > 1.9
        {
            let cooldown_ok = self
                .last_focus_sweep_ms
                .is_none_or(|t| telemetry.timestamp_ms.saturating_sub(t) >= 1500);
            if cooldown_ok {
                dir.trigger_focus_sweep = true;
                self.last_focus_sweep_ms = Some(telemetry.timestamp_ms);
            }
        }

        // 7. Adaptive Smart Torch (Anti-Whiteout Illumination)
        let dark_scene = telemetry.mean_luma < 0.16 && telemetry.iso >= 800.0;
        if dark_scene {
            let since = *self.low_light_since_ms.get_or_insert(telemetry.timestamp_ms);
            if telemetry.timestamp_ms.saturating_sub(since) >= 400 {
                if obs.glare_ratio > 0.12 && self.active_torch_level > 0.0 {
                    // Step down immediately if torch causes specular whiteout!
                    self.active_torch_level = (self.active_torch_level - 0.15).max(0.15);
                } else if self.active_torch_level < 0.1 {
                    // Start gently at 0.35, never blasting 100%
                    self.active_torch_level = 0.35;
                }
                dir.torch_level = Some(self.active_torch_level);
            }
        } else {
            self.low_light_since_ms = None;
            if self.active_torch_level > 0.0 && telemetry.mean_luma > 0.40 {
                self.active_torch_level = 0.0;
                dir.torch_level = Some(0.0);
            }
        }

        // 8. Smart, Non-Nagging Coaching Cues (only after > 1.2s localized without decode)
        if obs.primary_obb.is_some()
            && !obs.decoded_this_frame
            && obs.tracked_undecoded_ms >= 1200
        {
            dir.coaching_cue = if obs.glare_ratio > 0.20 {
                Some(CoachingCue::TiltToReduceGlare)
            } else if obs.obb_motion_px > 18.0 {
                Some(CoachingCue::HoldSteady)
            } else if obs.estimated_x_dim_px > 0.1 && obs.estimated_x_dim_px < 1.6 {
                Some(CoachingCue::MoveCloser)
            } else if obs.blur_sigma_px > 2.2
                && telemetry.focus_distance_m.is_some_and(|d| {
                    d <= telemetry.wide_min_focus_distance_m.unwrap_or(0.12)
                })
            {
                Some(CoachingCue::MoveBack)
            } else if telemetry.mean_luma < 0.12 {
                Some(CoachingCue::NeedMoreLight)
            } else {
                None
            };
        }

        dir
    }
}
