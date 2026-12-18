//! ISO/IEC 15416-inspired camera-estimated linear barcode print/scan quality grader.
//!
//! Computes Symbol Contrast (SC), Minimum Edge Contrast (EC_min), Modulation (MOD),
//! Defects (ERN_max / SC), Decodability, and overall A–F grade from a raw reflectance profile.

use crate::edges::extract_subpixel_runs;
use scanbro_types::QualityGrade;

/// Estimate an ISO/IEC 15416-inspired quality grade from a raw `[0.0, 1.0]` reflectance profile
/// and decoded symbol span (`start_pos..end_pos`) & `module_width_samples`.
pub fn grade_scan_profile(
    raw_profile: &[f32],
    norm_profile: &[f32],
    start_pos: f32,
    end_pos: f32,
    module_width_samples: f32,
    px_per_sample: f32,
    decode_confidence: f32,
) -> QualityGrade {
    let n = raw_profile.len();
    let s = (start_pos.floor() as usize).min(n.saturating_sub(1));
    let e = (end_pos.ceil() as usize).min(n.saturating_sub(1)).max(s + 1);
    let slice = &raw_profile[s..e.min(n)];

    let mut r_min = 1.0f32;
    let mut r_max = 0.0f32;
    for &v in slice {
        if v < r_min {
            r_min = v;
        }
        if v > r_max {
            r_max = v;
        }
    }
    let sc = (r_max - r_min).clamp(0.0, 1.0);

    // Measure minimum edge contrast across transitions inside the decoded span
    let runs = extract_subpixel_runs(norm_profile, 0.10);
    let mut ec_min = sc;
    let mut internal_runs = 0usize;
    for run in &runs {
        if run.start >= start_pos && (run.start + run.width) <= end_pos {
            let local_ec = run.contrast * sc;
            if local_ec < ec_min {
                ec_min = local_ec;
            }
            internal_runs += 1;
        }
    }
    if internal_runs == 0 {
        ec_min = sc * 0.5;
    }

    let modulation = if sc > 1e-4 {
        (ec_min / sc).clamp(0.0, 1.0)
    } else {
        0.0
    };

    // Defects proxy: max non-monotonic ripple inside bars/spaces normalized by SC
    let mut max_ern = 0.0f32;
    for run in &runs {
        if run.start < start_pos || (run.start + run.width) > end_pos || run.width < 3.0 {
            continue;
        }
        let rs = (run.start + run.width * 0.25).round() as usize;
        let re = (run.start + run.width * 0.75).round() as usize;
        if re > rs + 1 && re < n {
            let mut lo = 1.0f32;
            let mut hi = 0.0f32;
            for &v in &raw_profile[rs..=re] {
                if v < lo {
                    lo = v;
                }
                if v > hi {
                    hi = v;
                }
            }
            let ern = hi - lo;
            if ern > max_ern {
                max_ern = ern;
            }
        }
    }
    let defects = if sc > 1e-4 {
        (max_ern / sc).clamp(0.0, 1.0)
    } else {
        1.0
    };

    let decodability = decode_confidence.clamp(0.0, 1.0);

    // Map each ISO/IEC 15416 parameter to 0.0..4.0 grade
    let g_sc = grade_higher_better(sc, 0.70, 0.55, 0.40, 0.20);
    let g_ec = if ec_min >= 0.15 { 4.0 } else { 0.0 };
    let g_mod = grade_higher_better(modulation, 0.70, 0.60, 0.50, 0.40);
    let g_def = grade_lower_better(defects, 0.15, 0.20, 0.25, 0.30);
    let g_dec = grade_higher_better(decodability, 0.62, 0.50, 0.37, 0.25);

    // Overall scan grade is the minimum across parameters (ISO/IEC 15416 rule)
    let overall_score = g_sc.min(g_ec).min(g_mod).min(g_def).min(g_dec);
    let grade = match overall_score {
        x if x >= 3.5 => 'A',
        x if x >= 2.5 => 'B',
        x if x >= 1.5 => 'C',
        x if x >= 0.5 => 'D',
        _ => 'F',
    };

    QualityGrade {
        grade,
        overall_score,
        symbol_contrast: sc,
        min_edge_contrast: ec_min,
        modulation,
        defects,
        decodability,
        estimated_x_dim_px: module_width_samples * px_per_sample,
    }
}

#[inline]
fn grade_higher_better(v: f32, a: f32, b: f32, c: f32, d: f32) -> f32 {
    if v >= a {
        4.0
    } else if v >= b {
        3.0
    } else if v >= c {
        2.0
    } else if v >= d {
        1.0
    } else {
        0.0
    }
}

#[inline]
fn grade_lower_better(v: f32, a: f32, b: f32, c: f32, d: f32) -> f32 {
    if v <= a {
        4.0
    } else if v <= b {
        3.0
    } else if v <= c {
        2.0
    } else if v <= d {
        1.0
    } else {
        0.0
    }
}
