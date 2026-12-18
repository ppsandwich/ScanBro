//! Android JNI bindings for `dev.scanbro.app.ScanBroNativeSession`.
//!
//! Reads Android Camera2 `Image.Plane[0]` direct `ByteBuffer` memory with zero pixel copies
//! and exposes the complete `BroEngine` + `ScanBuffer` + X-Ray + Photo Rescue API to Kotlin.

use crate::ScanBroSession;
use jni::objects::{JByteBuffer, JClass, JString};
use jni::sys::{jboolean, jfloat, jfloatArray, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use scanbro_core::{CameraTelemetry, DedupPolicy, ScanRegion};

unsafe fn session_mut<'a>(handle: jlong) -> Option<&'a mut ScanBroSession> {
    if handle == 0 {
        None
    } else {
        Some(&mut *(handle as *mut ScanBroSession))
    }
}

fn jstr_or_empty(env: &JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeCreate(
    _env: JNIEnv,
    _class: JClass,
) -> jlong {
    Box::into_raw(Box::new(ScanBroSession::new())) as jlong
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if handle != 0 {
        unsafe {
            drop(Box::from_raw(handle as *mut ScanBroSession));
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeProcessLuma(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    luma_buffer: JByteBuffer,
    width: jint,
    height: jint,
    row_stride: jint,
    timestamp_ms: jlong,
    mean_luma: jfloat,
    iso: jfloat,
) -> jfloatArray {
    let mut packed = [0.0f32; 14];
    if let (Some(session), Ok(ptr), Ok(cap)) = (
        unsafe { session_mut(handle) },
        env.get_direct_buffer_address(&luma_buffer),
        env.get_direct_buffer_capacity(&luma_buffer),
    ) {
        let w = width.max(0) as u32;
        let h = height.max(0) as u32;
        let stride = row_stride.max(0) as usize;
        if w > 0 && h > 0 && stride >= w as usize {
            let needed = (h as usize - 1) * stride + w as usize;
            if cap >= needed {
                let luma = unsafe { std::slice::from_raw_parts(ptr, needed) };
                let tel = CameraTelemetry {
                    timestamp_ms: timestamp_ms.max(0) as u64,
                    mean_luma,
                    iso,
                    ..CameraTelemetry::default()
                };
                let r = session.process_luma(luma, w, h, stride, tel);
                packed = [
                    r.new_scans_appended as f32,
                    r.total_scans as f32,
                    r.candidate_obb_count as f32,
                    r.exposure_bias_ev,
                    r.bracket_alternate_ev as f32,
                    r.trigger_focus_sweep as f32,
                    r.prefer_macro_lens as f32,
                    r.torch_level,
                    r.request_high_res_crop as f32,
                    r.roi_valid as f32,
                    r.roi_x,
                    r.roi_y,
                    r.roi_w,
                    r.roi_h,
                ];
            }
        }
    }

    let arr = env
        .new_float_array(packed.len() as i32)
        .expect("Failed to allocate JNI float array");
    let _ = env.set_float_array_region(&arr, 0, &packed);
    arr.into_raw()
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeDecodeStillRgb(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    rgb_buffer: JByteBuffer,
    width: jint,
    height: jint,
    rgb_stride: jint,
    timestamp_ms: jlong,
    auto_append: jboolean,
) -> jstring {
    if let (Some(session), Ok(ptr), Ok(cap)) = (
        unsafe { session_mut(handle) },
        env.get_direct_buffer_address(&rgb_buffer),
        env.get_direct_buffer_capacity(&rgb_buffer),
    ) {
        let w = width.max(0) as u32;
        let h = height.max(0) as u32;
        let stride = rgb_stride.max(0) as usize;
        let needed = if h > 0 {
            (h as usize - 1) * stride + (w as usize) * 3
        } else {
            0
        };
        if w > 0 && h > 0 && stride >= (w as usize) * 3 && cap >= needed {
            let rgb = unsafe { std::slice::from_raw_parts(ptr, needed) };
            let json = session.decode_still_rgb(
                rgb,
                w,
                h,
                stride,
                timestamp_ms.max(0) as u64,
                auto_append != JNI_FALSE,
            );
            return jstr_or_empty(&env, &json);
        }
    }
    jstr_or_empty(&env, "[]")
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeLastFrameJson(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    if let Some(session) = unsafe { session_mut(handle) } {
        jstr_or_empty(&env, &session.last_frame_json)
    } else {
        jstr_or_empty(&env, "{}")
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeSetXRayEnabled(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    enabled: jboolean,
) {
    if let Some(session) = unsafe { session_mut(handle) } {
        session.engine.config_mut().enable_xray = enabled != JNI_FALSE;
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeSetDedupPolicy(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    policy: jint,
    cooldown_ms: jlong,
) {
    if let Some(session) = unsafe { session_mut(handle) } {
        let p = match policy {
            1 => DedupPolicy::UniqueOnly,
            2 => DedupPolicy::PauseAfterEachScan,
            _ => DedupPolicy::HoldLockWithCooldown {
                cooldown_ms: (cooldown_ms.max(200)) as u64,
            },
        };
        session.buffer.set_policy(p);
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeSetPaused(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    paused: jboolean,
) {
    if let Some(session) = unsafe { session_mut(handle) } {
        let is_paused = paused != JNI_FALSE;
        if !is_paused {
            session.engine.reset();
        }
        session.buffer.set_paused(is_paused);
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeSetPickMode(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    tap_to_pick: jboolean,
) {
    if let Some(session) = unsafe { session_mut(handle) } {
        session.tap_to_pick = tap_to_pick != JNI_FALSE;
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeSetCrosshairMode(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    enabled: jboolean,
) {
    if let Some(session) = unsafe { session_mut(handle) } {
        session.crosshair_only = enabled != JNI_FALSE;
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeSetScanRegion(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    x: jfloat,
    y: jfloat,
    width: jfloat,
    height: jfloat,
    laser_angle_rad: jfloat,
) {
    if let Some(session) = unsafe { session_mut(handle) } {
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
        session.engine.set_scan_region(reg);
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeAppendManual(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    payload: JString,
    symbology: JString,
    timestamp_ms: jlong,
) -> jboolean {
    let Some(session) = (unsafe { session_mut(handle) }) else {
        return JNI_FALSE;
    };
    let Ok(val) = env.get_string(&payload) else {
        return JNI_FALSE;
    };
    let sym = env
        .get_string(&symbology)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if session.append_manual(val.to_string_lossy().into_owned(), &sym, timestamp_ms.max(0) as u64) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeUndo(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    if unsafe { session_mut(handle) }.is_some_and(|s| s.buffer.undo()) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeRedo(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    if unsafe { session_mut(handle) }.is_some_and(|s| s.buffer.redo()) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeCanUndo(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    if unsafe { session_mut(handle) }.is_some_and(|s| s.buffer.can_undo()) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeCanRedo(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    if unsafe { session_mut(handle) }.is_some_and(|s| s.buffer.can_redo()) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeClear(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if let Some(session) = unsafe { session_mut(handle) } {
        session.buffer.clear();
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeApplyManualEdit(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    text: JString,
    timestamp_ms: jlong,
) {
    if let (Some(session), Ok(s)) = (unsafe { session_mut(handle) }, env.get_string(&text)) {
        session
            .buffer
            .apply_manual_edit(&s.to_string_lossy(), timestamp_ms.max(0) as u64);
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeCopyText(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    if let Some(session) = unsafe { session_mut(handle) } {
        jstr_or_empty(&env, &session.buffer.copy_text())
    } else {
        jstr_or_empty(&env, "")
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeExportCsv(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    if let Some(session) = unsafe { session_mut(handle) } {
        jstr_or_empty(&env, &session.buffer.export_csv())
    } else {
        jstr_or_empty(&env, "")
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_scanbro_app_ScanBroNativeSession_nativeExportJson(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    if let Some(session) = unsafe { session_mut(handle) } {
        jstr_or_empty(&env, &session.buffer.export_json())
    } else {
        jstr_or_empty(&env, "[]")
    }
}
