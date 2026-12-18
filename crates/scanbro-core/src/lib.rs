//! `scanbro-core`: End-to-End Resilient 1D Barcode Scanning Engine ("BroEngine").
//!
//! Orchestrates the full pure-Rust multi-stage cascade:
//! 1. Stage 2A (`scanbro-locate`): 360° Structure Tensor & Gradient Anisotropy OBB localizer
//! 2. Stage 3 (`scanbro-signal`): Oriented multi-scanline extraction, glare/scratch masking,
//!    envelope normalization, RGB/PCA chroma projection, and geometric rectification
//! 3. Stage 4 (`scanbro-decode`): Tier 1 Sub-Pixel E2E -> Tier 2 Deconvolution, Geometric
//!    Unwrapping, Blurred Deformable-Template Viterbi, & Spatial Half-Code Stitching
//! 4. Stage 5 (`scanbro-fuse`): Multi-frame temporal waveform super-resolution, soft LLR
//!    combining, zero-misread consensus guardrails, and unified `CameraDirective` output

pub mod scan_buffer;

pub use scan_buffer::{AppendOutcome, DedupPolicy, ScanBuffer, ScanEntry};
pub use scanbro_decode::tier1_e2e::DecoderOptions;
pub use scanbro_decode::CascadeDepth;
pub use scanbro_fuse::FusionConfig;
pub use scanbro_locate::LocatorConfig;
pub use scanbro_signal::SignalConfig;
pub use scanbro_types::*;

use scanbro_decode::{
    decode_extracted_signal, quality::grade_scan_profile, Stage4Outcome,
};
use scanbro_fuse::{
    camera_control::{CameraPolicyController, FrameObservations},
    TemporalFusionEngine,
};
use scanbro_locate::{locate_barcodes, locate_barcodes_multiscale, LocatorScratch};
use scanbro_signal::{extract_signal, ExtractedSignal};
use std::time::Instant;

/// Optional normalized `[0.0, 1.0]` sensor-space scan box + red laser-line orientation (radians).
/// When configured, `process_video_frame` restricts localization and direct laser-line extraction
/// strictly inside this bounded area for faster decoding and zero background clutter.
#[derive(Debug, Clone, Copy)]
pub struct ScanRegion {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Orientation of the user-facing red laser line in raw sensor coordinates (radians).
    pub laser_angle_rad: f32,
}

/// Top-level configuration for `BroEngine`.
#[derive(Debug, Clone)]
pub struct BroConfig {
    pub locator: LocatorConfig,
    pub signal: SignalConfig,
    pub decoder: DecoderOptions,
    pub fusion: FusionConfig,
    /// Stage 4 cascade depth during live video streaming.
    pub realtime_depth: CascadeDepth,
    /// Populate `XRayDiagnostics` telemetry snapshot (live waveform, blur, glare, ISO grade).
    pub enable_xray: bool,
    /// Compute ISO/IEC 15416-inspired quality grade on every verified decode.
    pub compute_quality_grade: bool,
    /// Enable on-demand RGB/PCA channel fallback when RGB plane is provided and luma fails.
    pub enable_chroma_fallback: bool,
    /// Optional bounded scan box + red laser-line guide in normalized sensor coordinates.
    pub scan_region: Option<ScanRegion>,
}

impl Default for BroConfig {
    fn default() -> Self {
        Self {
            locator: LocatorConfig::default(),
            signal: SignalConfig::default(),
            decoder: DecoderOptions::default(),
            fusion: FusionConfig::default(),
            realtime_depth: CascadeDepth::RealtimeResilient,
            enable_xray: false,
            compute_quality_grade: true,
            enable_chroma_fallback: true,
            scan_region: None,
        }
    }
}

/// Output emitted by `BroEngine::process_video_frame`.
#[derive(Debug, Clone)]
pub struct FrameOutput {
    /// Verified barcode decodes that passed checksums & Stage 5 multi-frame consensus.
    pub results: Vec<DecodeResult>,
    /// All localized candidate OBBs for live AR polygon rendering (and Shelf Tap-to-Pick).
    pub candidate_obbs: Vec<Obb>,
    /// Bidirectional machine-vision camera control directives for AVFoundation / Camera2.
    pub camera_directive: CameraDirective,
    /// Optional X-Ray Scan Lab live telemetry snapshot.
    pub xray: Option<XRayDiagnostics>,
}

/// Stateful, reusable BroEngine instance with pre-allocated scratch memory.
pub struct BroEngine {
    config: BroConfig,
    locator_scratch: LocatorScratch,
    fusion: TemporalFusionEngine,
    camera_policy: CameraPolicyController,
}

impl BroEngine {
    pub fn new(config: BroConfig) -> Self {
        let fusion = TemporalFusionEngine::new(config.fusion);
        Self {
            config,
            locator_scratch: LocatorScratch::default(),
            fusion,
            camera_policy: CameraPolicyController::default(),
        }
    }

    pub fn config(&self) -> &BroConfig {
        &self.config
    }

    pub fn config_mut(&mut self) -> &mut BroConfig {
        &mut self.config
    }

    /// Reset all temporal tracking, waveform ring buffers, and camera policy state.
    pub fn reset(&mut self) {
        self.fusion.reset();
        self.camera_policy.reset();
    }

    /// Restrict live video scanning to a normalized `[0.0, 1.0]` bounded scan box + red laser line.
    pub fn set_scan_region(&mut self, region: Option<ScanRegion>) {
        self.config.scan_region = region;
    }

    /// Process a single live camera video frame through the full Stage 2 -> 3 -> 4 -> 5 cascade.
    pub fn process_video_frame(
        &mut self,
        image: &ImageView<'_>,
        telemetry: Option<&CameraTelemetry>,
    ) -> FrameOutput {
        let t0 = Instant::now();
        let tel = telemetry.copied().unwrap_or_default();
        self.fusion.prune_stale(tel.timestamp_ms);

        // Optional zero-copy crop to the bounded viewfinder scan box + red laser line
        let (crop_x0, crop_y0, work_view, laser_obb) = if let Some(reg) = self.config.scan_region {
            if reg.width > 0.05 && reg.height > 0.05 && image.width >= 64 && image.height >= 64 {
                let x0 = (reg.x.clamp(0.0, 0.94) * image.width as f32).round() as u32;
                let y0 = (reg.y.clamp(0.0, 0.94) * image.height as f32).round() as u32;
                let cw = ((reg.width.clamp(0.05, 1.0) * image.width as f32).round() as u32)
                    .min(image.width.saturating_sub(x0))
                    .max(32)
                    .min(image.width);
                let ch = ((reg.height.clamp(0.05, 1.0) * image.height as f32).round() as u32)
                    .min(image.height.saturating_sub(y0))
                    .max(32)
                    .min(image.height);
                let offset = y0 as usize * image.luma_stride + x0 as usize;
                let needed = (ch as usize - 1) * image.luma_stride + cw as usize;
                if offset + needed <= image.luma.len() {
                    let sub = ImageView::from_luma_strided(
                        &image.luma[offset..],
                        cw,
                        ch,
                        image.luma_stride,
                    );
                    let horizontal = reg.laser_angle_rad.cos().abs() >= reg.laser_angle_rad.sin().abs();
                    let (obb_w, obb_h) = if horizontal {
                        (cw as f32 * 0.96, (ch as f32 * 0.56).max(20.0))
                    } else {
                        (ch as f32 * 0.96, (cw as f32 * 0.56).max(20.0))
                    };
                    let guide = Obb {
                        cx: cw as f32 * 0.5,
                        cy: ch as f32 * 0.5,
                        width: obb_w,
                        height: obb_h,
                        angle: reg.laser_angle_rad,
                        coherence: 0.75,
                        gradient_energy: 1.0,
                    };
                    (x0, y0, sub, Some(guide))
                } else {
                    (0, 0, *image, None)
                }
            } else {
                (0, 0, *image, None)
            }
        } else {
            (0, 0, *image, None)
        };

        // Stage 2A: 360° Structure Tensor localization strictly inside the active scan region
        let mut local_obbs =
            locate_barcodes(&work_view, &self.config.locator, &mut self.locator_scratch);

        // When bounded laser-line mode is active, include the direct red-line OBB so barcodes lined up
        // with the red line decode instantaneously even under blur or low contrast!
        if let Some(guide) = laser_obb {
            local_obbs.truncate(2);
            local_obbs.push(guide);
        }

        let offset_x = crop_x0 as f32;
        let offset_y = crop_y0 as f32;
        let full_obbs: Vec<Obb> = local_obbs
            .iter()
            .map(|o| Obb {
                cx: o.cx + offset_x,
                cy: o.cy + offset_y,
                ..*o
            })
            .collect();

        let mut results = Vec::new();
        let mut primary_obs = FrameObservations {
            img_width: image.width,
            img_height: image.height,
            primary_obb: full_obbs.first().copied(),
            ..FrameObservations::default()
        };
        let mut xray = if self.config.enable_xray {
            Some(XRayDiagnostics {
                obbs: full_obbs.clone(),
                ..XRayDiagnostics::default()
            })
        } else {
            None
        };

        for (obb_idx, obb) in local_obbs.iter().enumerate() {
            let full_obb = full_obbs[obb_idx];
            let (track_id, undecoded_ms, motion_px) =
                self.fusion.associate_obb(full_obb, tel.timestamp_ms);

            // Stage 3: Extract robust glare-masked, aligned 1D reflectance signal (Luma fast path)
            let Some(extracted) =
                extract_signal(&work_view, obb, ColorChannel::Luma, &self.config.signal)
            else {
                continue;
            };

            let raw_contrast = signal_contrast(&extracted.raw);
            let blur_px = extracted.blur_sigma_samples * extracted.px_per_sample;

            if obb_idx == 0 {
                primary_obs.glare_ratio = extracted.glare_ratio;
                primary_obs.blur_sigma_px = blur_px;
                primary_obs.tracked_undecoded_ms = undecoded_ms;
                primary_obs.obb_motion_px = motion_px;
                primary_obs.weak_luma_contrast = raw_contrast < 0.25;
            }

            // Stage 4: Adaptive multi-tier decode on Luma, then optional RGB/PCA channel fallback
            let mut decoded_hit: Option<(Stage4Outcome, ExtractedSignal)> = decode_extracted_signal(
                &extracted,
                &self.config.decoder,
                self.config.realtime_depth,
            )
            .map(|o| (o, extracted.clone()));

            if decoded_hit.is_none() && self.config.enable_chroma_fallback && work_view.rgb.is_some() {
                decoded_hit = self.try_chroma_channels(&work_view, obb, self.config.realtime_depth);
            }

            // Stage 5: Consensus verification OR temporal multi-frame super-resolution / stitching
            let verified = if let Some((outcome, used_sig)) = decoded_hit {
                self.fusion
                    .submit_decode(
                        track_id,
                        outcome,
                        tel.timestamp_ms,
                        self.config.decoder.code39_require_mod43,
                    )
                    .map(|v| (v, used_sig))
            } else {
                self.fusion
                    .fuse_and_recover(
                        track_id,
                        &extracted.normalized,
                        extracted.glare_ratio,
                        extracted.blur_sigma_samples,
                        extracted.detected_polarity,
                        &self.config.decoder,
                        tel.timestamp_ms,
                    )
                    .map(|v| (v, extracted.clone()))
            };

            if let Some((ver, used_sig)) = verified {
                let latency_us = t0.elapsed().as_micros() as u64;
                let quality = if self.config.compute_quality_grade || self.config.enable_xray {
                    Some(grade_scan_profile(
                        &used_sig.raw,
                        &used_sig.normalized,
                        ver.outcome.decode.start_pos,
                        ver.outcome.decode.end_pos,
                        ver.outcome.decode.module_width_samples,
                        used_sig.px_per_sample,
                        ver.outcome.decode.confidence,
                    ))
                } else {
                    None
                };

                let x_dim_px = ver.outcome.decode.module_width_samples * used_sig.px_per_sample;
                if obb_idx == 0 {
                    primary_obs.decoded_this_frame = true;
                    primary_obs.estimated_x_dim_px = x_dim_px;
                }

                if let Some(xr) = &mut xray {
                    if xr.active_waveform.is_empty() {
                        xr.active_waveform = used_sig.normalized.clone();
                        xr.blur_sigma_px = used_sig.blur_sigma_samples * used_sig.px_per_sample;
                        xr.glare_ratio = used_sig.glare_ratio;
                        xr.estimated_x_dim_px = x_dim_px;
                        xr.channel = Some(used_sig.channel);
                        xr.polarity = Some(ver.outcome.polarity);
                        xr.active_tier = Some(ver.outcome.tier);
                        xr.quality = quality;
                    }
                }

                // Deduplicate identical payload in same frame
                if !results.iter().any(|r: &DecodeResult| {
                    r.symbology == ver.outcome.decode.symbology
                        && r.payload == ver.outcome.decode.payload
                }) {
                    results.push(DecodeResult {
                        payload: ver.outcome.decode.payload,
                        raw_bytes: ver.outcome.decode.raw_bytes,
                        symbology: ver.outcome.decode.symbology,
                        tier: ver.outcome.tier,
                        confidence: ver.outcome.decode.confidence,
                        polygon: full_obb.corners(),
                        orientation_rad: full_obb.angle,
                        channel: used_sig.channel,
                        polarity: ver.outcome.polarity,
                        gs1_elements: ver.outcome.decode.gs1_elements,
                        quality,
                        decode_latency_us: latency_us,
                        frames_fused: ver.frames_fused,
                    });
                }
                // In bounded scan-region mode, stop once the lined-up barcode is verified
                if self.config.scan_region.is_some() {
                    break;
                }
            } else if obb_idx == 0 {
                if let Some(xr) = &mut xray {
                    xr.active_waveform = extracted.normalized;
                    xr.blur_sigma_px = blur_px;
                    xr.glare_ratio = extracted.glare_ratio;
                    xr.channel = Some(extracted.channel);
                    xr.polarity = Some(extracted.detected_polarity);
                }
            }
        }

        let camera_directive = self.camera_policy.compute_directive(&tel, &primary_obs);
        let frame_latency_us = t0.elapsed().as_micros() as u64;
        if let Some(xr) = &mut xray {
            xr.frame_latency_us = frame_latency_us;
        }

        FrameOutput {
            results,
            candidate_obbs: full_obbs,
            camera_directive,
            xray,
        }
    }

    /// Unconstrained Photo / Gallery Rescue Mode:
    /// Runs multi-scale OBB localization + full RGB/PCA channel sweep + slight angle refinement +
    /// full Stage 4 `PhotoRescue` cascade (multi-PSF deconvolution, projective/cylindrical unwrap,
    /// blurred deformable-template Viterbi, spatial half-code stitching) with single-frame output.
    pub fn decode_still_image(&mut self, image: &ImageView<'_>) -> Vec<DecodeResult> {
        let t0 = Instant::now();
        let mut obbs = locate_barcodes_multiscale(image, &mut self.locator_scratch);

        // If tightly cropped or thin-strip image yielded no OBB, add full-frame horizontal
        // (and vertical if tall enough) fallback OBBs.
        if obbs.is_empty() && image.width >= 32 && image.height >= 1 {
            obbs.push(Obb {
                cx: image.width as f32 * 0.5,
                cy: image.height as f32 * 0.5,
                width: image.width as f32 * 0.99,
                height: (image.height as f32 * 0.75).max(1.0),
                angle: 0.0,
                coherence: 0.5,
                gradient_energy: 1.0,
            });
            if image.height >= 48 {
                obbs.push(Obb {
                    cx: image.width as f32 * 0.5,
                    cy: image.height as f32 * 0.5,
                    width: image.height as f32 * 0.99,
                    height: (image.width as f32 * 0.75).max(1.0),
                    angle: core::f32::consts::FRAC_PI_2,
                    coherence: 0.5,
                    gradient_energy: 1.0,
                });
            }
        }

        let mut results = Vec::new();

        for obb in &obbs {
            // Try primary angle first, then slight ±4° angle perturbation if needed
            let angle_offsets = [0.0f32, 0.07, -0.07];
            let mut found_for_obb: Option<(Stage4Outcome, ExtractedSignal, Obb)> = None;

            'obb_search: for &da in &angle_offsets {
                let mut probe_obb = *obb;
                probe_obb.angle = normalize_angle_mod_pi(obb.angle + da);

                if let Some(extracted) =
                    extract_signal(image, &probe_obb, ColorChannel::Luma, &self.config.signal)
                {
                    if let Some(outcome) = decode_extracted_signal(
                        &extracted,
                        &self.config.decoder,
                        CascadeDepth::PhotoRescue,
                    ) {
                        found_for_obb = Some((outcome, extracted, probe_obb));
                        break 'obb_search;
                    }
                }

                if da == 0.0 && self.config.enable_chroma_fallback && image.rgb.is_some() {
                    if let Some((outcome, extracted)) =
                        self.try_chroma_channels(image, &probe_obb, CascadeDepth::PhotoRescue)
                    {
                        found_for_obb = Some((outcome, extracted, probe_obb));
                        break 'obb_search;
                    }
                }
            }

            if let Some((outcome, used_sig, used_obb)) = found_for_obb {
                if results.iter().any(|r: &DecodeResult| {
                    r.symbology == outcome.decode.symbology && r.payload == outcome.decode.payload
                }) {
                    continue;
                }
                let latency_us = t0.elapsed().as_micros() as u64;
                let quality = if self.config.compute_quality_grade {
                    Some(grade_scan_profile(
                        &used_sig.raw,
                        &used_sig.normalized,
                        outcome.decode.start_pos,
                        outcome.decode.end_pos,
                        outcome.decode.module_width_samples,
                        used_sig.px_per_sample,
                        outcome.decode.confidence,
                    ))
                } else {
                    None
                };

                results.push(DecodeResult {
                    payload: outcome.decode.payload,
                    raw_bytes: outcome.decode.raw_bytes,
                    symbology: outcome.decode.symbology,
                    tier: outcome.tier,
                    confidence: outcome.decode.confidence,
                    polygon: used_obb.corners(),
                    orientation_rad: used_obb.angle,
                    channel: used_sig.channel,
                    polarity: outcome.polarity,
                    gs1_elements: outcome.decode.gs1_elements,
                    quality,
                    decode_latency_us: latency_us,
                    frames_fused: 1,
                });
            }
        }

        results
    }

    fn try_chroma_channels(
        &self,
        image: &ImageView<'_>,
        obb: &Obb,
        depth: CascadeDepth,
    ) -> Option<(Stage4Outcome, ExtractedSignal)> {
        // Green channel first (optimal for red/orange/magenta ink on white!),
        // then PCA dominant contrast axis, then Red & Blue.
        let channels = [
            ColorChannel::Green,
            ColorChannel::Pca,
            ColorChannel::Red,
            ColorChannel::Blue,
        ];
        for ch in channels {
            if let Some(sig) = extract_signal(image, obb, ch, &self.config.signal) {
                if signal_contrast(&sig.raw) < 0.12 {
                    continue;
                }
                if let Some(outcome) = decode_extracted_signal(&sig, &self.config.decoder, depth) {
                    return Some((outcome, sig));
                }
            }
        }
        None
    }
}

fn signal_contrast(raw: &[f32]) -> f32 {
    if raw.is_empty() {
        return 0.0;
    }
    let mut lo = 1.0f32;
    let mut hi = 0.0f32;
    for &v in raw {
        if v < lo {
            lo = v;
        }
        if v > hi {
            hi = v;
        }
    }
    hi - lo
}
