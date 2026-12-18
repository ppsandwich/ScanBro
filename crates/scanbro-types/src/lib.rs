//! Shared domain types for `scanbro-core`.
//!
//! Designed for zero-overhead FFI transport, pre-allocated hot loops, and
//! deterministic cross-platform behaviour between iOS, Android, and desktop benchmarks.

use core::f32::consts::{FRAC_PI_2, PI};

/// 2D floating-point coordinate in full-resolution image pixel space.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point2 {
    pub x: f32,
    pub y: f32,
}

impl Point2 {
    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[inline]
    pub fn dist_sq(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        dx * dx + dy * dy
    }

    #[inline]
    pub fn dist(self, other: Self) -> f32 {
        self.dist_sq(other).sqrt()
    }
}

/// Normalized rectangle in `[0.0, 1.0]` image coordinates (for hardware AE/AF ROI directives).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl NormalizedRect {
    pub fn clamped(x: f32, y: f32, width: f32, height: f32) -> Self {
        let x = x.clamp(0.0, 1.0);
        let y = y.clamp(0.0, 1.0);
        let width = width.clamp(0.0, 1.0 - x);
        let height = height.clamp(0.0, 1.0 - y);
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Oriented Bounding Box (OBB) for a candidate 1D barcode region.
///
/// Convention:
/// - `angle` is the **scanline axis angle** (perpendicular to the barcode bars),
///   normalized to `[-PI/2, PI/2)` radians.
/// - `width` is the extent along `(cos(angle), sin(angle))` (barcode length, including quiet zones).
/// - `height` is the extent along `(-sin(angle), cos(angle))` (bar height).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obb {
    pub cx: f32,
    pub cy: f32,
    pub width: f32,
    pub height: f32,
    pub angle: f32,
    /// Mean structure-tensor directional coherence in `[0.0, 1.0]`.
    pub coherence: f32,
    /// Mean gradient energy (sharpness proxy).
    pub gradient_energy: f32,
}

impl Obb {
    #[inline]
    pub fn scan_axis(&self) -> (f32, f32) {
        (self.angle.cos(), self.angle.sin())
    }

    #[inline]
    pub fn bar_axis(&self) -> (f32, f32) {
        (-self.angle.sin(), self.angle.cos())
    }

    /// Returns the 4 corners ordered clockwise starting from top-left in OBB-local space.
    pub fn corners(&self) -> [Point2; 4] {
        let (ux, uy) = self.scan_axis();
        let (vx, vy) = self.bar_axis();
        let hw = self.width * 0.5;
        let hh = self.height * 0.5;

        [
            Point2::new(self.cx - ux * hw - vx * hh, self.cy - uy * hw - vy * hh),
            Point2::new(self.cx + ux * hw - vx * hh, self.cy + uy * hw - vy * hh),
            Point2::new(self.cx + ux * hw + vx * hh, self.cy + uy * hw + vy * hh),
            Point2::new(self.cx - ux * hw + vx * hh, self.cy - uy * hw + vy * hh),
        ]
    }

    /// Axis-aligned bounding box normalized to `[0.0, 1.0]` for camera ROI metering.
    pub fn normalized_aabb(&self, img_width: u32, img_height: u32) -> NormalizedRect {
        if img_width == 0 || img_height == 0 {
            return NormalizedRect::clamped(0.0, 0.0, 1.0, 1.0);
        }
        let corners = self.corners();
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in corners {
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_y = min_y.min(p.y);
            max_y = max_y.max(p.y);
        }
        let iw = img_width as f32;
        let ih = img_height as f32;
        NormalizedRect::clamped(
            min_x / iw,
            min_y / ih,
            (max_x - min_x) / iw,
            (max_y - min_y) / ih,
        )
    }

    #[inline]
    pub fn area(&self) -> f32 {
        self.width * self.height
    }
}

/// Minimal angular difference between two undirected line orientations modulo PI, in `[0, PI/2]`.
#[inline]
pub fn angle_diff_mod_pi(a: f32, b: f32) -> f32 {
    let mut d = (a - b).rem_euclid(PI);
    if d > FRAC_PI_2 {
        d = PI - d;
    }
    d
}

/// Normalize an undirected orientation angle into `[-PI/2, PI/2)`.
#[inline]
pub fn normalize_angle_mod_pi(mut a: f32) -> f32 {
    a = a.rem_euclid(PI);
    if a >= FRAC_PI_2 {
        a -= PI;
    }
    a
}

/// Zero-copy view over an input image frame (native YUV luma plane + optional packed RGB).
#[derive(Debug, Clone, Copy)]
pub struct ImageView<'a> {
    pub width: u32,
    pub height: u32,
    /// Row stride in bytes for `luma`. Must be `>= width`.
    pub luma_stride: usize,
    /// Native 8-bit luminance (Y) plane.
    pub luma: &'a [u8],
    /// Optional packed 24-bit RGB buffer (`width * height * 3` or `rgb_stride * height`)
    /// used on-demand for coloured-ink recovery (e.g., red bars on white) or RGB PCA.
    pub rgb: Option<&'a [u8]>,
    pub rgb_stride: usize,
}

impl<'a> ImageView<'a> {
    pub fn from_luma(luma: &'a [u8], width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            luma_stride: width as usize,
            luma,
            rgb: None,
            rgb_stride: 0,
        }
    }

    pub fn from_luma_strided(luma: &'a [u8], width: u32, height: u32, luma_stride: usize) -> Self {
        Self {
            width,
            height,
            luma_stride,
            luma,
            rgb: None,
            rgb_stride: 0,
        }
    }

    pub fn with_rgb(mut self, rgb: &'a [u8], rgb_stride: usize) -> Self {
        self.rgb = Some(rgb);
        self.rgb_stride = rgb_stride;
        self
    }

    #[inline]
    pub fn luma_at(&self, x: u32, y: u32) -> u8 {
        self.luma[y as usize * self.luma_stride + x as usize]
    }

    #[inline]
    pub fn rgb_at(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        let rgb = self.rgb?;
        let idx = y as usize * self.rgb_stride + x as usize * 3;
        if idx + 2 < rgb.len() {
            Some([rgb[idx], rgb[idx + 1], rgb[idx + 2]])
        } else {
            None
        }
    }

    pub fn is_valid(&self) -> bool {
        if self.width == 0 || self.height == 0 || self.luma_stride < self.width as usize {
            return false;
        }
        let needed = (self.height as usize - 1) * self.luma_stride + self.width as usize;
        if self.luma.len() < needed {
            return false;
        }
        if let Some(rgb) = self.rgb {
            if self.rgb_stride < self.width as usize * 3 {
                return false;
            }
            let rgb_needed =
                (self.height as usize - 1) * self.rgb_stride + self.width as usize * 3;
            if rgb.len() < rgb_needed {
                return false;
            }
        }
        true
    }
}

/// Supported 1D barcode symbologies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Symbology {
    Ean13,
    Ean8,
    UpcA,
    UpcE,
    Code128,
    Gs1128,
    Code39,
    Code93,
    Itf,
    Itf14,
    Codabar,
}

impl Symbology {
    pub const ALL: &'static [Symbology] = &[
        Symbology::Ean13,
        Symbology::Ean8,
        Symbology::UpcA,
        Symbology::UpcE,
        Symbology::Code128,
        Symbology::Gs1128,
        Symbology::Code39,
        Symbology::Code93,
        Symbology::Itf,
        Symbology::Itf14,
        Symbology::Codabar,
    ];

    /// Whether the symbology carries a mandatory built-in checksum in the standard.
    #[inline]
    pub const fn has_mandatory_checksum(self) -> bool {
        matches!(
            self,
            Symbology::Ean13
                | Symbology::Ean8
                | Symbology::UpcA
                | Symbology::UpcE
                | Symbology::Code128
                | Symbology::Gs1128
                | Symbology::Code93
                | Symbology::Itf14
        )
    }

    /// Default minimum independent agreeing video frames required by Stage 5 consensus
    /// for Tier 1 high-confidence decodes. Weak symbologies require >= 2 frames.
    #[inline]
    pub const fn default_min_consensus_frames(self) -> u8 {
        if self.has_mandatory_checksum() {
            1
        } else {
            2
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Symbology::Ean13 => "EAN-13",
            Symbology::Ean8 => "EAN-8",
            Symbology::UpcA => "UPC-A",
            Symbology::UpcE => "UPC-E",
            Symbology::Code128 => "Code 128",
            Symbology::Gs1128 => "GS1-128",
            Symbology::Code39 => "Code 39",
            Symbology::Code93 => "Code 93",
            Symbology::Itf => "ITF",
            Symbology::Itf14 => "ITF-14",
            Symbology::Codabar => "Codabar",
        }
    }
}

/// Which recovery tier in the BroEngine cascade produced the decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecodeTier {
    /// Sub-pixel Edge-to-Similar-Edge deterministic fast path.
    Tier1E2e,
    /// Soft-decision blurred deformable templates + Viterbi/HMM.
    Tier2SoftViterbi,
    /// 1D regularized deconvolution followed by deterministic/soft decode.
    Tier2Deconv,
    /// Geometric projective cross-ratio or cylindrical unwrapping recovery.
    Tier2GeometricUnwrap,
    /// Spatial half-code stitching (left half + right half across scanline bands).
    Tier2HalfStitch,
    /// Multi-frame temporal waveform super-resolution / LLR accumulation / temporal stitch.
    TemporalFused,
}

impl DecodeTier {
    pub const fn label(self) -> &'static str {
        match self {
            DecodeTier::Tier1E2e => "Instant E2E",
            DecodeTier::Tier2SoftViterbi => "Soft Viterbi",
            DecodeTier::Tier2Deconv => "1D Deconv",
            DecodeTier::Tier2GeometricUnwrap => "Geom Unwrap",
            DecodeTier::Tier2HalfStitch => "Half-Stitch",
            DecodeTier::TemporalFused => "Temporal Fused",
        }
    }
}

/// Colour channel projection used to extract the 1D reflectance profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorChannel {
    Luma,
    Red,
    Green,
    Blue,
    Pca,
}

/// Reflectance polarity of the decoded barcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Polarity {
    /// Dark bars on bright background (standard).
    Normal,
    /// Bright bars on dark background (e.g., matte-black drink cans).
    Inverted,
}

/// Parsed GS1 Application Identifier element from a GS1-128 barcode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gs1Element {
    pub ai: String,
    pub label: String,
    pub value: String,
}

/// ISO/IEC 15416-inspired camera-estimated print/scan quality grade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityGrade {
    /// Letter grade `'A'`, `'B'`, `'C'`, `'D'`, or `'F'`.
    pub grade: char,
    /// Numeric ANSI/ISO score in `[0.0, 4.0]`.
    pub overall_score: f32,
    /// Symbol Contrast (`R_max - R_min`) in `[0.0, 1.0]`.
    pub symbol_contrast: f32,
    /// Minimum Edge Contrast across transitions in `[0.0, 1.0]`.
    pub min_edge_contrast: f32,
    /// Modulation (`EC_min / SC`) in `[0.0, 1.0]`.
    pub modulation: f32,
    /// Defects (`ERN_max / SC`) in `[0.0, 1.0]` (lower is better).
    pub defects: f32,
    /// Decodability proxy in `[0.0, 1.0]`.
    pub decodability: f32,
    /// Estimated narrowest bar width (X-dimension) in pixels.
    pub estimated_x_dim_px: f32,
}

/// Verified decoded barcode event emitted by `BroEngine`.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodeResult {
    pub payload: String,
    pub raw_bytes: Vec<u8>,
    pub symbology: Symbology,
    pub tier: DecodeTier,
    /// Confidence score in `[0.0, 1.0]`.
    pub confidence: f32,
    /// Oriented AR polygon corners in full-resolution image coordinates.
    pub polygon: [Point2; 4],
    /// Scanline orientation angle in radians (`[-PI/2, PI/2)`).
    pub orientation_rad: f32,
    pub channel: ColorChannel,
    pub polarity: Polarity,
    pub gs1_elements: Vec<Gs1Element>,
    pub quality: Option<QualityGrade>,
    pub decode_latency_us: u64,
    /// Number of independent frames fused/agreed upon to produce this event.
    pub frames_fused: u8,
}

/// Hardware camera telemetry supplied by iOS AVFoundation / Android Camera2 each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraTelemetry {
    pub timestamp_ms: u64,
    /// Current shutter exposure duration in nanoseconds.
    pub exposure_ns: u64,
    /// Current sensor ISO sensitivity.
    pub iso: f32,
    /// Mean scene luma in `[0.0, 1.0]`.
    pub mean_luma: f32,
    /// Estimated focus distance in meters (if reported by lens).
    pub focus_distance_m: Option<f32>,
    /// Minimum focus distance of the primary wide lens in meters.
    pub wide_min_focus_distance_m: Option<f32>,
    pub has_macro_lens: bool,
    pub is_macro_active: bool,
    /// Current torch level in `[0.0, 1.0]`.
    pub torch_level: f32,
}

impl Default for CameraTelemetry {
    fn default() -> Self {
        Self {
            timestamp_ms: 0,
            exposure_ns: 4_000_000, // 1/250s
            iso: 200.0,
            mean_luma: 0.5,
            focus_distance_m: None,
            wide_min_focus_distance_m: Some(0.12),
            has_macro_lens: false,
            is_macro_active: false,
            torch_level: 0.0,
        }
    }
}

/// Plain-language non-nagging coaching cue shown only after >1.2s localization without decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoachingCue {
    MoveCloser,
    MoveBack,
    TiltToReduceGlare,
    HoldSteady,
    NeedMoreLight,
}

impl CoachingCue {
    pub const fn message(self) -> &'static str {
        match self {
            CoachingCue::MoveCloser => "Move slightly closer",
            CoachingCue::MoveBack => "Hold a touch further back",
            CoachingCue::TiltToReduceGlare => "Tilt slightly to cut glare",
            CoachingCue::HoldSteady => "Hold steady",
            CoachingCue::NeedMoreLight => "Need slightly more light",
        }
    }
}

/// Bidirectional machine-vision camera control directive returned by `scanbro-core`
/// so camera policy stays unified across iOS (`AVFoundation`) and Android (`Camera2`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraDirective {
    /// Hardware AE/AF metering ROI centered on the active tracked barcode.
    pub ae_af_roi: Option<NormalizedRect>,
    /// Target maximum exposure duration in nanoseconds (motion-freeze policy: <= 1/250s).
    pub max_exposure_ns: Option<u64>,
    /// Suggested EV exposure bias adjustment (e.g., `-1.0` EV under specular glare).
    pub exposure_bias_ev: Option<f32>,
    /// Whether the camera shell should alternate 2-frame EV bracketing (0 EV / -1.5 EV).
    pub bracket_alternate_ev: bool,
    /// Trigger a throttled one-shot focus sweep to escape CAF hunting.
    pub trigger_focus_sweep: bool,
    /// Switch to macro-capable ultra-wide/macro lens (`Some(true)`) or back (`Some(false)`).
    pub prefer_macro_lens: Option<bool>,
    /// Adaptive low-glare torch level in `[0.0, 1.0]`.
    pub torch_level: Option<f32>,
    /// Request an RGB crop on the next frame for chromatic ink / PCA analysis.
    pub request_rgb_roi: Option<NormalizedRect>,
    /// Request a high-res / 4K sensor center crop to protect Nyquist X-dimension >= 2 px.
    pub request_high_res_crop: bool,
    /// Optional non-nagging user guidance cue.
    pub coaching_cue: Option<CoachingCue>,
}

/// Live telemetry snapshot powering the X-Ray Scan Lab diagnostic HUD.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct XRayDiagnostics {
    pub obbs: Vec<Obb>,
    /// Normalized 1D composite reflectance waveform `[0.0, 1.0]` for the oscilloscope.
    pub active_waveform: Vec<f32>,
    pub blur_sigma_px: f32,
    pub glare_ratio: f32,
    pub estimated_x_dim_px: f32,
    pub channel: Option<ColorChannel>,
    pub polarity: Option<Polarity>,
    pub active_tier: Option<DecodeTier>,
    pub frame_latency_us: u64,
    pub quality: Option<QualityGrade>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obb_corners_axis_aligned() {
        let obb = Obb {
            cx: 100.0,
            cy: 50.0,
            width: 80.0,
            height: 20.0,
            angle: 0.0,
            coherence: 0.9,
            gradient_energy: 500.0,
        };
        let c = obb.corners();
        assert!((c[0].x - 60.0).abs() < 1e-4 && (c[0].y - 40.0).abs() < 1e-4);
        assert!((c[1].x - 140.0).abs() < 1e-4 && (c[1].y - 40.0).abs() < 1e-4);
        assert!((c[2].x - 140.0).abs() < 1e-4 && (c[2].y - 60.0).abs() < 1e-4);
        assert!((c[3].x - 60.0).abs() < 1e-4 && (c[3].y - 60.0).abs() < 1e-4);
    }

    #[test]
    fn angle_diff_wraps_mod_pi() {
        let a = 1.50; // ~86 deg
        let b = -1.50; // ~-86 deg (only ~8 deg apart mod 180 deg)
        let d = angle_diff_mod_pi(a, b);
        assert!((d - (PI - 3.0)).abs() < 1e-5);
    }
}
