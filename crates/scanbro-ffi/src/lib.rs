//! Zero-copy C-ABI & Android JNI bridge exposing `BroEngine` + `ScanBuffer` to native
//! Swift (iOS SwiftUI/AVFoundation) and Kotlin (Android Compose/Camera2) mobile shells.

#[cfg(target_os = "android")]
pub mod android_jni;

use scanbro_core::{
    AppendOutcome, BroConfig, BroEngine, CameraTelemetry, DecodeResult, DecodeTier, DedupPolicy,
    FrameOutput, ImageView, ScanBuffer, ScanRegion, Symbology,
};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

/// Opaque session owning a `BroEngine`, its paired one-scan-per-line `ScanBuffer`,
/// and the latest frame snapshot JSON (AR polygons, X-Ray oscilloscope, GS1 AIs, coaching cues).
pub struct ScanBroSession {
    pub(crate) engine: BroEngine,
    pub(crate) buffer: ScanBuffer,
    pub(crate) tap_to_pick: bool,
    pub(crate) crosshair_only: bool,
    pub(crate) last_frame_json: String,
}

/// C-ABI fast-path summary returned after processing a live video frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ScanBroFrameReport {
    pub new_scans_appended: u32,
    pub total_scans: u32,
    pub candidate_obb_count: u32,
    pub exposure_bias_ev: f32,
    pub bracket_alternate_ev: u8,
    pub trigger_focus_sweep: u8,
    /// `1` = switch to macro, `-1` = leave macro, `0` = no change.
    pub prefer_macro_lens: i8,
    /// Suggested torch level `[0.0, 1.0]`, or `-1.0` if no change.
    pub torch_level: f32,
    pub request_high_res_crop: u8,
    /// Normalized AE/AF ROI `[x, y, w, h]`; `roi_valid == 1` when present.
    pub roi_valid: u8,
    pub roi_x: f32,
    pub roi_y: f32,
    pub roi_w: f32,
    pub roi_h: f32,
}

impl ScanBroSession {
    pub fn new() -> Self {
        Self {
            engine: BroEngine::new(BroConfig::default()),
            buffer: ScanBuffer::new(DedupPolicy::default()),
            tap_to_pick: false,
            crosshair_only: false,
            last_frame_json: String::from("{}"),
        }
    }

    pub fn process_luma(
        &mut self,
        luma: &[u8],
        width: u32,
        height: u32,
        stride: usize,
        telemetry: CameraTelemetry,
    ) -> ScanBroFrameReport {
        let view = ImageView::from_luma_strided(luma, width, height, stride);
        let output = self.engine.process_video_frame(&view, Some(&telemetry));

        let filtered: Vec<&DecodeResult> = output
            .results
            .iter()
            .filter(|r| {
                if !self.crosshair_only {
                    return true;
                }
                polygon_near_center(&r.polygon, width as f32, height as f32)
            })
            .collect();

        let visible: Vec<&str> = filtered.iter().map(|r| r.payload.as_str()).collect();
        self.buffer.tick_frame_seen(&visible, telemetry.timestamp_ms);

        let mut appended = 0u32;
        if !self.tap_to_pick {
            for r in &filtered {
                if self.buffer.append_scan(
                    r.payload.clone(),
                    r.symbology,
                    r.tier,
                    telemetry.timestamp_ms,
                ) == AppendOutcome::Appended
                {
                    appended += 1;
                }
            }
        }

        self.last_frame_json = serialize_frame_output(&output, &self.buffer, width, height);

        let dir = &output.camera_directive;
        let (roi_valid, roi_x, roi_y, roi_w, roi_h) = match dir.ae_af_roi {
            Some(r) => (1, r.x, r.y, r.width, r.height),
            None => (0, 0.0, 0.0, 0.0, 0.0),
        };

        ScanBroFrameReport {
            new_scans_appended: appended,
            total_scans: self.buffer.scan_count() as u32,
            candidate_obb_count: output.candidate_obbs.len() as u32,
            exposure_bias_ev: dir.exposure_bias_ev.unwrap_or(0.0),
            bracket_alternate_ev: u8::from(dir.bracket_alternate_ev),
            trigger_focus_sweep: u8::from(dir.trigger_focus_sweep),
            prefer_macro_lens: match dir.prefer_macro_lens {
                Some(true) => 1,
                Some(false) => -1,
                None => 0,
            },
            torch_level: dir.torch_level.unwrap_or(-1.0),
            request_high_res_crop: u8::from(dir.request_high_res_crop),
            roi_valid,
            roi_x,
            roi_y,
            roi_w,
            roi_h,
        }
    }

    pub fn decode_still_rgb(
        &mut self,
        rgb: &[u8],
        width: u32,
        height: u32,
        rgb_stride: usize,
        timestamp_ms: u64,
        auto_append: bool,
    ) -> String {
        let mut luma = Vec::with_capacity((width as usize) * (height as usize));
        for y in 0..height as usize {
            let row = &rgb[y * rgb_stride..y * rgb_stride + (width as usize) * 3];
            for px in row.chunks_exact(3) {
                let lum = (77u32 * px[0] as u32 + 150u32 * px[1] as u32 + 29u32 * px[2] as u32) >> 8;
                luma.push(lum as u8);
            }
        }
        let view = ImageView::from_luma(&luma, width, height).with_rgb(rgb, rgb_stride);
        let results = self.engine.decode_still_image(&view);
        if auto_append {
            for r in &results {
                self.buffer
                    .append_explicit(r.payload.clone(), r.symbology, r.tier, timestamp_ms);
            }
        }
        serialize_results_array(&results, width, height)
    }

    pub fn append_manual(&mut self, payload: String, symbology_name: &str, timestamp_ms: u64) -> bool {
        let sym = parse_symbology_name(symbology_name).unwrap_or(Symbology::Code128);
        self.buffer
            .append_explicit(payload, sym, DecodeTier::Tier1E2e, timestamp_ms)
            == AppendOutcome::Appended
    }
}

impl Default for ScanBroSession {
    fn default() -> Self {
        Self::new()
    }
}

fn polygon_near_center(poly: &[scanbro_core::Point2; 4], w: f32, h: f32) -> bool {
    let cx = 0.25 * (poly[0].x + poly[1].x + poly[2].x + poly[3].x);
    let cy = 0.25 * (poly[0].y + poly[1].y + poly[2].y + poly[3].y);
    let dx = (cx / w.max(1.0) - 0.5).abs();
    let dy = (cy / h.max(1.0) - 0.5).abs();
    dx <= 0.16 && dy <= 0.16
}

fn parse_symbology_name(name: &str) -> Option<Symbology> {
    Symbology::ALL
        .iter()
        .copied()
        .find(|s| s.name().eq_ignore_ascii_case(name))
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn serialize_results_array(results: &[DecodeResult], img_w: u32, img_h: u32) -> String {
    let iw = img_w.max(1) as f32;
    let ih = img_h.max(1) as f32;
    let mut out = String::from("[");
    for (i, r) in results.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let grade = r.quality.map(|q| q.grade.to_string()).unwrap_or_default();
        let xdim = r.quality.map(|q| q.estimated_x_dim_px).unwrap_or(0.0);
        let mut gs1 = String::from("[");
        for (gi, el) in r.gs1_elements.iter().enumerate() {
            if gi > 0 {
                gs1.push(',');
            }
            gs1.push_str(&format!(
                "{{\"ai\":\"{}\",\"label\":\"{}\",\"value\":\"{}\"}}",
                json_escape(&el.ai),
                json_escape(&el.label),
                json_escape(&el.value)
            ));
        }
        gs1.push(']');

        out.push_str(&format!(
            "{{\"payload\":\"{}\",\"symbology\":\"{}\",\"tier\":\"{}\",\"confidence\":{:.3},\"polygon\":[[{:.4},{:.4}],[{:.4},{:.4}],[{:.4},{:.4}],[{:.4},{:.4}]],\"grade\":\"{}\",\"x_dim_px\":{:.2},\"latency_us\":{},\"frames_fused\":{},\"gs1\":{}}}",
            json_escape(&r.payload),
            r.symbology.name(),
            r.tier.label(),
            r.confidence,
            r.polygon[0].x / iw, r.polygon[0].y / ih,
            r.polygon[1].x / iw, r.polygon[1].y / ih,
            r.polygon[2].x / iw, r.polygon[2].y / ih,
            r.polygon[3].x / iw, r.polygon[3].y / ih,
            grade,
            xdim,
            r.decode_latency_us,
            r.frames_fused,
            gs1
        ));
    }
    out.push(']');
    out
}

fn serialize_frame_output(
    output: &FrameOutput,
    buffer: &ScanBuffer,
    img_w: u32,
    img_h: u32,
) -> String {
    let iw = img_w.max(1) as f32;
    let ih = img_h.max(1) as f32;
    let results_json = serialize_results_array(&output.results, img_w, img_h);

    let mut obbs_json = String::from("[");
    for (i, obb) in output.candidate_obbs.iter().enumerate() {
        if i > 0 {
            obbs_json.push(',');
        }
        let c = obb.corners();
        obbs_json.push_str(&format!(
            "{{\"angle\":{:.4},\"coherence\":{:.3},\"corners\":[[{:.4},{:.4}],[{:.4},{:.4}],[{:.4},{:.4}],[{:.4},{:.4}]]}}",
            obb.angle,
            obb.coherence,
            c[0].x / iw, c[0].y / ih,
            c[1].x / iw, c[1].y / ih,
            c[2].x / iw, c[2].y / ih,
            c[3].x / iw, c[3].y / ih,
        ));
    }
    obbs_json.push(']');

    let cue_json = match output.camera_directive.coaching_cue {
        Some(c) => format!("\"{}\"", c.message()),
        None => String::from("null"),
    };

    let xray_json = if let Some(xr) = &output.xray {
        // Downsample oscilloscope waveform to 96 points for silky 60fps UI canvas rendering
        let mut wf = String::from("[");
        if !xr.active_waveform.is_empty() {
            let target = 96usize.min(xr.active_waveform.len());
            let step = (xr.active_waveform.len() as f32) / (target as f32);
            for i in 0..target {
                if i > 0 {
                    wf.push(',');
                }
                let idx = ((i as f32) * step) as usize;
                let v = xr.active_waveform[idx.min(xr.active_waveform.len() - 1)];
                wf.push_str(&format!("{:.3}", v));
            }
        }
        wf.push(']');
        let tier = xr.active_tier.map(|t| t.label()).unwrap_or("");
        let grade = xr.quality.map(|q| q.grade.to_string()).unwrap_or_default();
        format!(
            "{{\"waveform\":{wf},\"blur_sigma_px\":{:.2},\"glare_ratio\":{:.3},\"x_dim_px\":{:.2},\"tier\":\"{tier}\",\"grade\":\"{grade}\",\"latency_us\":{}}}",
            xr.blur_sigma_px, xr.glare_ratio, xr.estimated_x_dim_px, xr.frame_latency_us
        )
    } else {
        String::from("null")
    };

    format!(
        "{{\"results\":{results_json},\"obbs\":{obbs_json},\"coaching_cue\":{cue_json},\"xray\":{xray_json},\"buffer\":{{\"count\":{},\"can_undo\":{},\"can_redo\":{},\"paused\":{}}}}}",
        buffer.scan_count(),
        buffer.can_undo(),
        buffer.can_redo(),
        buffer.is_paused()
    )
}

fn to_c_string(s: String) -> *mut c_char {
    CString::new(s)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

// ============================================================================
// C-ABI Exports (used by iOS Swift via scanbro.h / XCFramework & desktop C callers)
// ============================================================================

#[no_mangle]
pub extern "C" fn scanbro_session_create() -> *mut ScanBroSession {
    Box::into_raw(Box::new(ScanBroSession::new()))
}

#[no_mangle]
/// # Safety
/// `session` must be a valid pointer returned by `scanbro_session_create` and not freed twice.
pub unsafe extern "C" fn scanbro_session_destroy(session: *mut ScanBroSession) {
    if !session.is_null() {
        drop(Box::from_raw(session));
    }
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_set_xray_enabled(session: *mut ScanBroSession, enabled: u8) {
    if !session.is_null() {
        (*session).engine.config_mut().enable_xray = enabled != 0;
    }
}

#[no_mangle]
/// `policy`: `0` = HoldLockWithCooldown, `1` = UniqueOnly, `2` = PauseAfterEachScan.
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_set_dedup_policy(
    session: *mut ScanBroSession,
    policy: u8,
    cooldown_ms: u64,
) {
    if !session.is_null() {
        let p = match policy {
            1 => DedupPolicy::UniqueOnly,
            2 => DedupPolicy::PauseAfterEachScan,
            _ => DedupPolicy::HoldLockWithCooldown {
                cooldown_ms: cooldown_ms.max(200),
            },
        };
        (*session).buffer.set_policy(p);
    }
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_set_paused(session: *mut ScanBroSession, paused: u8) {
    if !session.is_null() {
        let is_paused = paused != 0;
        if !is_paused {
            (*session).engine.reset();
        }
        (*session).buffer.set_paused(is_paused);
    }
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_set_pick_mode(session: *mut ScanBroSession, tap_to_pick: u8) {
    if !session.is_null() {
        (*session).tap_to_pick = tap_to_pick != 0;
    }
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_set_crosshair_mode(session: *mut ScanBroSession, enabled: u8) {
    if !session.is_null() {
        (*session).crosshair_only = enabled != 0;
    }
}

#[no_mangle]
/// Restrict live video scanning to a normalized `[0.0, 1.0]` bounded scan box + red laser line.
/// Pass `width <= 0` or `height <= 0` to revert to full-frame search.
///
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_set_scan_region(
    session: *mut ScanBroSession,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    laser_angle_rad: f32,
) {
    if !session.is_null() {
        let reg = if width > 0.05 && height > 0.05 {
            Some(ScanRegion {
                x,
                y,
                width,
                height,
                laser_angle_rad,
            })
        } else {
            None
        };
        (*session).engine.set_scan_region(reg);
    }
}

#[no_mangle]
/// Process a zero-copy native luma camera plane (`CVPixelBuffer` Y-plane on iOS or
/// `Image.Plane[0]` on Android Camera2).
///
/// # Safety
/// `session` must be valid. `luma_ptr` must be valid for at least `(height - 1) * stride + width` bytes.
pub unsafe extern "C" fn scanbro_process_luma_frame(
    session: *mut ScanBroSession,
    luma_ptr: *const u8,
    width: u32,
    height: u32,
    stride: usize,
    timestamp_ms: u64,
    mean_luma: f32,
    iso: f32,
) -> ScanBroFrameReport {
    if session.is_null() || luma_ptr.is_null() || width == 0 || height == 0 || stride < width as usize
    {
        return ScanBroFrameReport::default();
    }
    let total_bytes = (height as usize - 1) * stride + width as usize;
    let luma = std::slice::from_raw_parts(luma_ptr, total_bytes);
    let telemetry = CameraTelemetry {
        timestamp_ms,
        mean_luma,
        iso,
        ..CameraTelemetry::default()
    };
    (*session).process_luma(luma, width, height, stride, telemetry)
}

#[no_mangle]
/// Photo / Gallery Rescue Mode: decode an RGB still photo through the unconstrained full-depth
/// pure-Rust pipeline and return a JSON array of decoded results. Caller frees with `scanbro_string_free`.
///
/// # Safety
/// `session` must be valid. `rgb_ptr` must be valid for at least `(height - 1) * rgb_stride + width * 3` bytes.
pub unsafe extern "C" fn scanbro_decode_still_rgb(
    session: *mut ScanBroSession,
    rgb_ptr: *const u8,
    width: u32,
    height: u32,
    rgb_stride: usize,
    timestamp_ms: u64,
    auto_append: u8,
) -> *mut c_char {
    if session.is_null()
        || rgb_ptr.is_null()
        || width == 0
        || height == 0
        || rgb_stride < width as usize * 3
    {
        return to_c_string("[]".to_string());
    }
    let total = (height as usize - 1) * rgb_stride + width as usize * 3;
    let rgb = std::slice::from_raw_parts(rgb_ptr, total);
    let json = (*session).decode_still_rgb(
        rgb,
        width,
        height,
        rgb_stride,
        timestamp_ms,
        auto_append != 0,
    );
    to_c_string(json)
}

#[no_mangle]
/// Return the latest frame JSON snapshot (AR polygons, decoded results, GS1 AIs, coaching cue, X-Ray waveform).
/// Caller must free with `scanbro_string_free`.
///
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_last_frame_json(session: *const ScanBroSession) -> *mut c_char {
    if session.is_null() {
        return to_c_string("{}".to_string());
    }
    to_c_string((*session).last_frame_json.clone())
}

#[no_mangle]
/// Append a user-selected barcode (e.g. from Multi-Barcode Tap-to-Pick or Gallery Rescue).
///
/// # Safety
/// `session`, `payload`, and `symbology` must be valid null-terminated UTF-8 strings.
pub unsafe extern "C" fn scanbro_buffer_append_manual(
    session: *mut ScanBroSession,
    payload: *const c_char,
    symbology: *const c_char,
    timestamp_ms: u64,
) -> u8 {
    if session.is_null() || payload.is_null() {
        return 0;
    }
    let Ok(val) = CStr::from_ptr(payload).to_str() else {
        return 0;
    };
    let sym = if symbology.is_null() {
        ""
    } else {
        CStr::from_ptr(symbology).to_str().unwrap_or("")
    };
    u8::from((*session).append_manual(val.to_string(), sym, timestamp_ms))
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_buffer_undo(session: *mut ScanBroSession) -> u8 {
    if session.is_null() {
        return 0;
    }
    u8::from((*session).buffer.undo())
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_buffer_redo(session: *mut ScanBroSession) -> u8 {
    if session.is_null() {
        return 0;
    }
    u8::from((*session).buffer.redo())
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_buffer_can_undo(session: *const ScanBroSession) -> u8 {
    if session.is_null() {
        return 0;
    }
    u8::from((*session).buffer.can_undo())
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_buffer_can_redo(session: *const ScanBroSession) -> u8 {
    if session.is_null() {
        return 0;
    }
    u8::from((*session).buffer.can_redo())
}

#[no_mangle]
/// # Safety
/// `session` must be valid.
pub unsafe extern "C" fn scanbro_buffer_clear(session: *mut ScanBroSession) {
    if !session.is_null() {
        (*session).buffer.clear();
    }
}

#[no_mangle]
/// # Safety
/// `session` and `utf8_text` must be valid null-terminated UTF-8.
pub unsafe extern "C" fn scanbro_buffer_apply_manual_edit(
    session: *mut ScanBroSession,
    utf8_text: *const c_char,
    timestamp_ms: u64,
) {
    if session.is_null() || utf8_text.is_null() {
        return;
    }
    if let Ok(text) = CStr::from_ptr(utf8_text).to_str() {
        (*session).buffer.apply_manual_edit(text, timestamp_ms);
    }
}

#[no_mangle]
/// # Safety
/// `session` must be valid. Free with `scanbro_string_free`.
pub unsafe extern "C" fn scanbro_buffer_copy_text(session: *const ScanBroSession) -> *mut c_char {
    if session.is_null() {
        return std::ptr::null_mut();
    }
    to_c_string((*session).buffer.copy_text())
}

#[no_mangle]
/// # Safety
/// `session` must be valid. Free with `scanbro_string_free`.
pub unsafe extern "C" fn scanbro_buffer_export_csv(session: *const ScanBroSession) -> *mut c_char {
    if session.is_null() {
        return std::ptr::null_mut();
    }
    to_c_string((*session).buffer.export_csv())
}

#[no_mangle]
/// # Safety
/// `session` must be valid. Free with `scanbro_string_free`.
pub unsafe extern "C" fn scanbro_buffer_export_json(session: *const ScanBroSession) -> *mut c_char {
    if session.is_null() {
        return std::ptr::null_mut();
    }
    to_c_string((*session).buffer.export_json())
}

#[no_mangle]
/// # Safety
/// `ptr` must have been returned by a `scanbro_*` function returning `*mut c_char`.
pub unsafe extern "C" fn scanbro_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_session_lifecycle_undo_redo_and_exports() {
        unsafe {
            let s = scanbro_session_create();
            assert!(!s.is_null());
            scanbro_set_xray_enabled(s, 1);

            let pay = CString::new("4006381333931").unwrap();
            let sym = CString::new("EAN-13").unwrap();
            assert_eq!(scanbro_buffer_append_manual(s, pay.as_ptr(), sym.as_ptr(), 100), 1);
            assert_eq!(scanbro_buffer_can_undo(s), 1);
            assert_eq!(scanbro_buffer_can_redo(s), 0);

            let csv = scanbro_buffer_export_csv(s);
            assert!(CStr::from_ptr(csv).to_str().unwrap().contains("4006381333931"));
            scanbro_string_free(csv);

            assert_eq!(scanbro_buffer_undo(s), 1);
            assert_eq!(scanbro_buffer_can_redo(s), 1);
            assert_eq!(scanbro_buffer_redo(s), 1);

            let copied = scanbro_buffer_copy_text(s);
            assert_eq!(CStr::from_ptr(copied).to_str().unwrap(), "4006381333931");
            scanbro_string_free(copied);

            scanbro_session_destroy(s);
        }
    }
}
