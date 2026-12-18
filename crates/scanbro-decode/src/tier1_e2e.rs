//! Tier 1: Sub-Pixel Edge-to-Similar-Edge (E2E) Deterministic 1D Decoders (< 2 ms).
//!
//! Uses similar-edge distances (`bar + space` pairs) and guard-calibrated ink-spread
//! compensation to decode EAN-13/8, UPC-A/E, Code 128/GS1-128, Code 93, Code 39,
//! ITF/ITF-14, and Codabar cleanly even under ±30% thermal bloom / dot gain.

use crate::edges::Run;
use scanbro_symbologies::{
    codabar::{decode_codabar_mask, is_codabar_start_stop},
    code128::{
        decode_code128_symbols, pattern_e2e, CODE128_PATTERNS, CODE128_STOP, CODE_START_A,
        CODE_START_B, CODE_START_C,
    },
    code39::{decode_code39_mask, verify_code39_mod43, CODE39_START_STOP_MASK},
    code93::{code93_e2e, decode_code93_values, CODE93_PATTERNS, CODE93_START_STOP},
    ean_upc::{
        ean13_first_digit_from_parity, expand_upce_to_upca, upce_from_parity,
        verify_ean_upc_checksum, EanParity, G_PATTERNS, L_PATTERNS,
    },
    gs1::parse_gs1,
    itf::{decode_itf_mask, verify_itf14},
};
use scanbro_types::{Gs1Element, Symbology};

/// Internal Tier 1 decoded candidate before geometric polygon / telemetry decoration.
#[derive(Debug, Clone)]
pub struct RawDecode {
    pub payload: String,
    pub raw_bytes: Vec<u8>,
    pub symbology: Symbology,
    pub confidence: f32,
    pub gs1_elements: Vec<Gs1Element>,
    /// Start and end positions in sample coordinates.
    pub start_pos: f32,
    pub end_pos: f32,
    /// Estimated module width (X-dimension) in samples.
    pub module_width_samples: f32,
}

/// Configuration flags for Tier 1 symbology decoding.
#[derive(Debug, Clone, Copy)]
pub struct DecoderOptions {
    pub enable_ean_upc: bool,
    pub enable_code128: bool,
    pub enable_code39: bool,
    pub enable_code93: bool,
    pub enable_itf: bool,
    pub enable_codabar: bool,
    /// Require Code 39 Mod-43 check digit (strips check digit from payload when enabled).
    pub code39_require_mod43: bool,
    /// Minimum even digit count for general ITF (default: 6).
    pub itf_min_digits: usize,
    /// Return 12-digit UPC-A instead of 13-digit EAN-13 when leading digit is `'0'`.
    pub upca_as_12_digits: bool,
}

impl Default for DecoderOptions {
    fn default() -> Self {
        Self {
            enable_ean_upc: true,
            enable_code128: true,
            enable_code39: true,
            enable_code93: true,
            enable_itf: true,
            enable_codabar: true,
            code39_require_mod43: false,
            itf_min_digits: 6,
            upca_as_12_digits: true,
        }
    }
}

/// Partial EAN-13 / UPC-A half-code extracted from a single scanline band (for spatial/temporal stitching).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ean13Half {
    pub is_left: bool,
    /// For left half: `digits = [d1..d6]` and `first_digit = Some(d0)` from L/G parity.
    /// For right half: `digits = [d7..d12]` and `first_digit = None`.
    pub digits: [u8; 6],
    pub first_digit: Option<u8>,
    pub module_width_samples: f32,
    pub confidence: f32,
    pub start_pos: f32,
    pub end_pos: f32,
}

/// Attempt Tier 1 deterministic E2E decoding across all enabled symbologies (both forward and reversed).
pub fn decode_runs_tier1(runs: &[Run], opts: &DecoderOptions) -> Option<RawDecode> {
    if runs.len() < 15 {
        return None;
    }

    if let Some(d) = decode_runs_one_direction(runs, opts) {
        return Some(d);
    }

    // Try reversed direction (handles 180-degree upside-down barcodes!)
    let rev: Vec<Run> = runs.iter().rev().copied().collect();
    decode_runs_one_direction(&rev, opts)
}

fn decode_runs_one_direction(runs: &[Run], opts: &DecoderOptions) -> Option<RawDecode> {
    // Check mandatory-checksum symbologies first to avoid weak-symbology false steals!
    if opts.enable_ean_upc {
        if let Some(d) = decode_ean13_upca(runs, opts.upca_as_12_digits) {
            return Some(d);
        }
        if let Some(d) = decode_ean8(runs) {
            return Some(d);
        }
        if let Some(d) = decode_upce(runs) {
            return Some(d);
        }
    }
    if opts.enable_code128 {
        if let Some(d) = decode_code128(runs) {
            return Some(d);
        }
    }
    if opts.enable_code93 {
        if let Some(d) = decode_code93(runs) {
            return Some(d);
        }
    }
    if opts.enable_code39 {
        if let Some(d) = decode_code39(runs, opts.code39_require_mod43) {
            return Some(d);
        }
    }
    if opts.enable_itf {
        if let Some(d) = decode_itf(runs, opts.itf_min_digits) {
            return Some(d);
        }
    }
    if opts.enable_codabar {
        if let Some(d) = decode_codabar(runs) {
            return Some(d);
        }
    }
    None
}

// ============================================================================
// EAN-13 / UPC-A / EAN-8 / UPC-E (Ink-Spread-Compensated E2E)
// ============================================================================

/// Match a 3-element `1:1:1` guard `[bar, space, bar]` starting at `runs[idx]`.
/// Returns `(module_width, ink_bias)` where `ink_bias = 0.5 * (avg_bar - space)`.
#[inline]
fn match_guard_3(runs: &[Run], idx: usize) -> Option<(f32, f32)> {
    if idx + 2 >= runs.len() || !runs[idx].is_bar {
        return None;
    }
    let b0 = runs[idx].width;
    let s0 = runs[idx + 1].width;
    let b1 = runs[idx + 2].width;
    let total = b0 + s0 + b1;
    let mod_w = total / 3.0;
    if mod_w < 0.7 {
        return None;
    }
    // Two outer bars should be similar in width (even under strong ink spread!)
    if (b0 - b1).abs() > mod_w * 0.75 {
        return None;
    }
    // Allow generous ink spread (±45%) between bars and space, since E2E handles it!
    let avg_b = 0.5 * (b0 + b1);
    if avg_b < mod_w * 0.45 || avg_b > mod_w * 1.65 || s0 < mod_w * 0.35 || s0 > mod_w * 1.65 {
        return None;
    }
    let ink_bias = (0.5 * (avg_b - s0)).clamp(-mod_w * 0.45, mod_w * 0.45);
    Some((mod_w, ink_bias))
}

/// Match a 5-element `1:1:1:1:1` center guard `[space, bar, space, bar, space]` at `runs[idx]`.
#[inline]
fn match_center_guard(runs: &[Run], idx: usize, expected_mod: f32) -> Option<(f32, f32)> {
    if idx + 4 >= runs.len() || runs[idx].is_bar {
        return None;
    }
    let s0 = runs[idx].width;
    let b0 = runs[idx + 1].width;
    let s1 = runs[idx + 2].width;
    let b1 = runs[idx + 3].width;
    let s2 = runs[idx + 4].width;
    let total = s0 + b0 + s1 + b1 + s2;
    let mod_w = total / 5.0;
    if (mod_w - expected_mod).abs() > expected_mod * 0.40 {
        return None;
    }
    let avg_b = 0.5 * (b0 + b1);
    let avg_s = (s0 + s1 + s2) / 3.0;
    if (b0 - b1).abs() > mod_w * 0.8 || (s0 - s2).abs() > mod_w * 0.9 {
        return None;
    }
    let ink_bias = (0.5 * (avg_b - avg_s)).clamp(-mod_w * 0.45, mod_w * 0.45);
    Some((mod_w, ink_bias))
}

/// Decode a single 4-element EAN/UPC digit using ink-spread-invariant E2E distances
/// plus guard-calibrated bar-sum tie-breaking for `(1 vs 7)` and `(2 vs 8)`.
fn decode_ean_digit_e2e(
    w: [f32; 4],
    is_right: bool,
    ink_bias: f32,
) -> Option<(u8, EanParity, f32)> {
    let total = w[0] + w[1] + w[2] + w[3];
    if total < 2.5 {
        return None;
    }
    let scale = 7.0 / total;
    // E2E similar-edge sums: 100% invariant to uniform ink spread!
    let e1 = (w[0] + w[1]) * scale;
    let e2 = (w[1] + w[2]) * scale;

    // Compensate individual widths with guard-estimated ink bias for tie-breaking
    // Left half: [space, bar, space, bar]; Right half: [bar, space, bar, space]
    let adj = if is_right {
        [
            (w[0] - ink_bias).max(0.1) * scale,
            (w[1] + ink_bias).max(0.1) * scale,
            (w[2] - ink_bias).max(0.1) * scale,
            (w[3] + ink_bias).max(0.1) * scale,
        ]
    } else {
        [
            (w[0] + ink_bias).max(0.1) * scale,
            (w[1] - ink_bias).max(0.1) * scale,
            (w[2] + ink_bias).max(0.1) * scale,
            (w[3] - ink_bias).max(0.1) * scale,
        ]
    };

    let mut best_digit = 0u8;
    let mut best_parity = EanParity::L;
    let mut best_err = f32::INFINITY;

    let eval_table = |table: &[[u8; 4]; 10],
                      parity: EanParity,
                      best_digit: &mut u8,
                      best_parity: &mut EanParity,
                      best_err: &mut f32| {
        for (d, pat) in table.iter().enumerate() {
            let pe1 = (pat[0] + pat[1]) as f32;
            let pe2 = (pat[1] + pat[2]) as f32;
            let e2e_err = (e1 - pe1).abs() + (e2 - pe2).abs();
            // Gentle weight on ink-compensated raw widths resolves (1/7, 2/8) cleanly
            let raw_err = (adj[0] - pat[0] as f32).abs()
                + (adj[1] - pat[1] as f32).abs()
                + (adj[2] - pat[2] as f32).abs()
                + (adj[3] - pat[3] as f32).abs();
            let err = e2e_err + 0.30 * raw_err;
            if err < *best_err {
                *best_err = err;
                *best_digit = d as u8;
                *best_parity = parity;
            }
        }
    };

    eval_table(&L_PATTERNS, EanParity::L, &mut best_digit, &mut best_parity, &mut best_err);
    if !is_right {
        eval_table(&G_PATTERNS, EanParity::G, &mut best_digit, &mut best_parity, &mut best_err);
    }

    if best_err <= 1.00 {
        Some((best_digit, best_parity, best_err))
    } else {
        None
    }
}

fn decode_ean13_upca(runs: &[Run], upca_as_12: bool) -> Option<RawDecode> {
    // Total runs in EAN-13: 3 (start) + 24 (left) + 5 (center) + 24 (right) + 3 (end) = 59
    if runs.len() < 61 {
        return None;
    }

    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - 59) {
        let Some((mod_start, bias_start)) = match_guard_3(runs, i) else {
            continue;
        };
        // Check left quiet zone (>= 2.5 modules; generous for cropped edges, still rejects interior clutter)
        if runs[i - 1].is_bar || runs[i - 1].width < mod_start * 2.5 {
            continue;
        }
        // Check center guard at i + 27 and end guard at i + 56
        let Some((mod_center, bias_center)) = match_center_guard(runs, i + 27, mod_start) else {
            continue;
        };
        let Some((mod_end, bias_end)) = match_guard_3(runs, i + 56) else {
            continue;
        };
        if (mod_end - mod_start).abs() > mod_start * 0.45 {
            continue;
        }
        // Check right quiet zone
        if runs[i + 59].is_bar || runs[i + 59].width < mod_end * 2.5 {
            continue;
        }

        let avg_bias = (bias_start + bias_center + bias_end) / 3.0;
        let avg_mod = (mod_start + mod_center + mod_end) / 3.0;

        let mut digits = [0u8; 13];
        let mut parity_mask = 0u8;
        let mut total_err = 0.0f32;
        let mut ok = true;

        // Decode 6 left digits
        for k in 0..6 {
            let base = i + 3 + k * 4;
            let w = [
                runs[base].width,
                runs[base + 1].width,
                runs[base + 2].width,
                runs[base + 3].width,
            ];
            let sum_w = w[0] + w[1] + w[2] + w[3];
            if (sum_w / 7.0 - avg_mod).abs() > avg_mod * 0.45 {
                ok = false;
                break;
            }
            let Some((d, par, err)) = decode_ean_digit_e2e(w, false, avg_bias) else {
                ok = false;
                break;
            };
            digits[1 + k] = d;
            if par == EanParity::G {
                parity_mask |= 1 << (5 - k);
            }
            total_err += err;
        }
        if !ok {
            continue;
        }
        let Some(first_digit) = ean13_first_digit_from_parity(parity_mask) else {
            continue;
        };
        digits[0] = first_digit;

        // Decode 6 right digits
        for k in 0..6 {
            let base = i + 32 + k * 4;
            let w = [
                runs[base].width,
                runs[base + 1].width,
                runs[base + 2].width,
                runs[base + 3].width,
            ];
            let sum_w = w[0] + w[1] + w[2] + w[3];
            if (sum_w / 7.0 - avg_mod).abs() > avg_mod * 0.45 {
                ok = false;
                break;
            }
            let Some((d, _, err)) = decode_ean_digit_e2e(w, true, avg_bias) else {
                ok = false;
                break;
            };
            digits[7 + k] = d;
            total_err += err;
        }
        if !ok || !verify_ean_upc_checksum(&digits) {
            continue;
        }

        let mean_err = total_err / 12.0;
        if mean_err > 0.52 {
            continue;
        }
        let conf = (1.0 - mean_err / 1.2).clamp(0.45, 0.99);
        let (symbology, payload) = if upca_as_12 && digits[0] == 0 {
            let s: String = digits[1..].iter().map(|&d| (b'0' + d) as char).collect();
            (Symbology::UpcA, s)
        } else {
            let s: String = digits.iter().map(|&d| (b'0' + d) as char).collect();
            (Symbology::Ean13, s)
        };

        let start_pos = runs[i].start;
        let end_pos = runs[i + 58].start + runs[i + 58].width;
        let candidate = RawDecode {
            raw_bytes: payload.as_bytes().to_vec(),
            payload,
            symbology,
            confidence: conf,
            gs1_elements: Vec::new(),
            start_pos,
            end_pos,
            module_width_samples: (end_pos - start_pos) / 95.0,
        };
        if best.as_ref().is_none_or(|b| candidate.confidence > b.confidence) {
            best = Some(candidate);
        }
    }

    best
}

/// Extract independently valid EAN-13 left halves (start..center) and right halves (center..end)
/// from `runs` (and reversed `runs`) for spatial & temporal half-code stitching.
pub fn extract_ean13_halves(runs: &[Run]) -> Vec<Ean13Half> {
    let mut out = Vec::new();
    extract_ean13_halves_dir(runs, &mut out);
    let rev: Vec<Run> = runs.iter().rev().copied().collect();
    extract_ean13_halves_dir(&rev, &mut out);
    out
}

fn extract_ean13_halves_dir(runs: &[Run], out: &mut Vec<Ean13Half>) {
    if runs.len() < 34 {
        return;
    }

    // Left halves: qz + 3(start) + 24(6 digits) + 4(center s0,b0,s1,b1) + trailing space s2
    for i in 1..(runs.len().saturating_sub(31)) {
        let Some((mod_s, bias_s)) = match_guard_3(runs, i) else {
            continue;
        };
        if runs[i - 1].is_bar || runs[i - 1].width < mod_s * 2.5 {
            continue;
        }
        // Center guard [s0, b0, s1, b1, s2]: s2 may be widened if white glare covers the right half!
        let c = i + 27;
        if c + 4 >= runs.len() || runs[c].is_bar {
            continue;
        }
        let mod_c = (runs[c].width + runs[c + 1].width + runs[c + 2].width + runs[c + 3].width) / 4.0;
        if (mod_c - mod_s).abs() > mod_s * 0.40
            || (runs[c + 1].width - runs[c + 3].width).abs() > mod_c * 0.8
            || runs[c + 4].width < mod_c * 0.45
        {
            continue;
        }
        let avg_b_c = 0.5 * (runs[c + 1].width + runs[c + 3].width);
        let avg_s_c = 0.5 * (runs[c].width + runs[c + 2].width);
        let bias_c = (0.5 * (avg_b_c - avg_s_c)).clamp(-mod_c * 0.45, mod_c * 0.45);
        let bias = 0.5 * (bias_s + bias_c);
        let avg_mod = 0.5 * (mod_s + mod_c);
        let mut digits = [0u8; 6];
        let mut mask = 0u8;
        let mut err_sum = 0.0f32;
        let mut ok = true;

        for k in 0..6 {
            let base = i + 3 + k * 4;
            let w = [
                runs[base].width,
                runs[base + 1].width,
                runs[base + 2].width,
                runs[base + 3].width,
            ];
            let sum_w = w[0] + w[1] + w[2] + w[3];
            if (sum_w / 7.0 - avg_mod).abs() > avg_mod * 0.38 {
                ok = false;
                break;
            }
            let Some((d, par, err)) = decode_ean_digit_e2e(w, false, bias) else {
                ok = false;
                break;
            };
            digits[k] = d;
            if par == EanParity::G {
                mask |= 1 << (5 - k);
            }
            err_sum += err;
        }
        if ok && (err_sum / 6.0) <= 0.55 {
            if let Some(first_digit) = ean13_first_digit_from_parity(mask) {
                let start_pos = runs[i].start;
                let end_pos = runs[c + 3].start + runs[c + 3].width + avg_mod;
                out.push(Ean13Half {
                    is_left: true,
                    digits,
                    first_digit: Some(first_digit),
                    module_width_samples: (end_pos - start_pos) / 50.0,
                    confidence: (1.0 - (err_sum / 6.0) / 1.5).clamp(0.4, 0.98),
                    start_pos,
                    end_pos,
                });
            }
        }
    }

    // Right halves: s0(center space, may be widened by left glare) + 4(b0,s1,b1,s2) + 24(6 digits) + 3(end) + qz
    for i in 0..(runs.len().saturating_sub(32)) {
        if runs[i].is_bar {
            continue;
        }
        let Some((mod_e, bias_e)) = match_guard_3(runs, i + 29) else {
            continue;
        };
        if runs[i + 32].is_bar || runs[i + 32].width < mod_e * 2.5 {
            continue;
        }
        let mod_c = (runs[i + 1].width + runs[i + 2].width + runs[i + 3].width + runs[i + 4].width) / 4.0;
        if (mod_c - mod_e).abs() > mod_e * 0.40
            || (runs[i + 1].width - runs[i + 3].width).abs() > mod_c * 0.8
            || runs[i].width < mod_c * 0.45
        {
            continue;
        }
        let avg_b_c = 0.5 * (runs[i + 1].width + runs[i + 3].width);
        let avg_s_c = 0.5 * (runs[i + 2].width + runs[i + 4].width);
        let bias_c = (0.5 * (avg_b_c - avg_s_c)).clamp(-mod_c * 0.45, mod_c * 0.45);
        let bias = 0.5 * (bias_c + bias_e);
        let avg_mod = 0.5 * (mod_c + mod_e);
        let mut digits = [0u8; 6];
        let mut err_sum = 0.0f32;
        let mut ok = true;

        for k in 0..6 {
            let base = i + 5 + k * 4;
            let w = [
                runs[base].width,
                runs[base + 1].width,
                runs[base + 2].width,
                runs[base + 3].width,
            ];
            let sum_w = w[0] + w[1] + w[2] + w[3];
            if (sum_w / 7.0 - avg_mod).abs() > avg_mod * 0.38 {
                ok = false;
                break;
            }
            let Some((d, _, err)) = decode_ean_digit_e2e(w, true, bias) else {
                ok = false;
                break;
            };
            digits[k] = d;
            err_sum += err;
        }
        if ok && (err_sum / 6.0) <= 0.55 {
            let start_pos = runs[i + 1].start - avg_mod;
            let end_pos = runs[i + 31].start + runs[i + 31].width;
            out.push(Ean13Half {
                is_left: false,
                digits,
                first_digit: None,
                module_width_samples: (end_pos - start_pos) / 50.0,
                confidence: (1.0 - (err_sum / 6.0) / 1.5).clamp(0.4, 0.98),
                start_pos,
                end_pos,
            });
        }
    }
}

/// Stitch compatible EAN-13 left and right halves (verified by scale compatibility + Mod-10 checksum).
pub fn stitch_ean13_halves(
    halves: &[Ean13Half],
    upca_as_12: bool,
) -> Option<RawDecode> {
    let mut best: Option<RawDecode> = None;
    for l in halves.iter().filter(|h| h.is_left) {
        let Some(d0) = l.first_digit else { continue };
        for r in halves.iter().filter(|h| !h.is_left) {
            let scale_ratio = l.module_width_samples / r.module_width_samples.max(0.01);
            if !(0.85..=1.18).contains(&scale_ratio) {
                continue;
            }
            let mut full = [0u8; 13];
            full[0] = d0;
            full[1..7].copy_from_slice(&l.digits);
            full[7..13].copy_from_slice(&r.digits);
            if !verify_ean_upc_checksum(&full) {
                continue;
            }
            let conf = (0.5 * (l.confidence + r.confidence) * 0.95).clamp(0.4, 0.95);
            let (symbology, payload): (Symbology, String) = if upca_as_12 && full[0] == 0 {
                (
                    Symbology::UpcA,
                    full[1..].iter().map(|&d| (b'0' + d) as char).collect(),
                )
            } else {
                (
                    Symbology::Ean13,
                    full.iter().map(|&d| (b'0' + d) as char).collect(),
                )
            };
            let cand = RawDecode {
                raw_bytes: payload.as_bytes().to_vec(),
                payload,
                symbology,
                confidence: conf,
                gs1_elements: Vec::new(),
                start_pos: l.start_pos.min(r.start_pos),
                end_pos: l.end_pos.max(r.end_pos),
                module_width_samples: 0.5 * (l.module_width_samples + r.module_width_samples),
            };
            if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
                best = Some(cand);
            }
        }
    }
    best
}

fn decode_ean8(runs: &[Run]) -> Option<RawDecode> {
    // 3(start) + 16(left) + 5(center) + 16(right) + 3(end) = 43 runs
    if runs.len() < 45 {
        return None;
    }
    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - 43) {
        let Some((mod_s, bias_s)) = match_guard_3(runs, i) else {
            continue;
        };
        if runs[i - 1].is_bar || runs[i - 1].width < mod_s * 2.5 {
            continue;
        }
        let Some((mod_c, bias_c)) = match_center_guard(runs, i + 19, mod_s) else {
            continue;
        };
        let Some((mod_e, bias_e)) = match_guard_3(runs, i + 40) else {
            continue;
        };
        if (mod_e - mod_s).abs() > mod_s * 0.45 {
            continue;
        }
        if runs[i + 43].is_bar || runs[i + 43].width < mod_e * 2.5 {
            continue;
        }

        let avg_bias = (bias_s + bias_c + bias_e) / 3.0;
        let avg_mod = (mod_s + mod_c + mod_e) / 3.0;
        let mut digits = [0u8; 8];
        let mut err_sum = 0.0f32;
        let mut ok = true;

        for k in 0..4 {
            let base = i + 3 + k * 4;
            let w = [
                runs[base].width,
                runs[base + 1].width,
                runs[base + 2].width,
                runs[base + 3].width,
            ];
            let sum_w = w[0] + w[1] + w[2] + w[3];
            if (sum_w / 7.0 - avg_mod).abs() > avg_mod * 0.35 {
                ok = false;
                break;
            }
            let Some((d, par, err)) = decode_ean_digit_e2e(w, false, avg_bias) else {
                ok = false;
                break;
            };
            if par != EanParity::L {
                ok = false;
                break;
            }
            digits[k] = d;
            err_sum += err;
        }
        if !ok {
            continue;
        }
        for k in 0..4 {
            let base = i + 24 + k * 4;
            let w = [
                runs[base].width,
                runs[base + 1].width,
                runs[base + 2].width,
                runs[base + 3].width,
            ];
            let sum_w = w[0] + w[1] + w[2] + w[3];
            if (sum_w / 7.0 - avg_mod).abs() > avg_mod * 0.35 {
                ok = false;
                break;
            }
            let Some((d, _, err)) = decode_ean_digit_e2e(w, true, avg_bias) else {
                ok = false;
                break;
            };
            digits[4 + k] = d;
            err_sum += err;
        }
        if !ok || !verify_ean_upc_checksum(&digits) || (err_sum / 8.0) > 0.48 {
            continue;
        }
        let payload: String = digits.iter().map(|&d| (b'0' + d) as char).collect();
        let conf = (1.0 - (err_sum / 8.0) / 1.5).clamp(0.45, 0.99);
        let start_pos = runs[i].start;
        let end_pos = runs[i + 42].start + runs[i + 42].width;
        let cand = RawDecode {
            raw_bytes: payload.as_bytes().to_vec(),
            payload,
            symbology: Symbology::Ean8,
            confidence: conf,
            gs1_elements: Vec::new(),
            start_pos,
            end_pos,
            module_width_samples: avg_mod,
        };
        if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
            best = Some(cand);
        }
    }
    best
}

fn decode_upce(runs: &[Run]) -> Option<RawDecode> {
    // 3(start) + 24(6 digits) + 6(end guard 010101) = 33 runs
    if runs.len() < 35 {
        return None;
    }
    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - 33) {
        let Some((mod_s, bias_s)) = match_guard_3(runs, i) else {
            continue;
        };
        if runs[i - 1].is_bar || runs[i - 1].width < mod_s * 4.5 {
            continue;
        }
        // 6-element UPC-E end guard [space, bar, space, bar, space, bar] at i + 27
        let eg = i + 27;
        if runs[eg].is_bar {
            continue;
        }
        let end_total: f32 = (0..6).map(|k| runs[eg + k].width).sum();
        let mod_e = end_total / 6.0;
        if (mod_e - mod_s).abs() > mod_s * 0.30 {
            continue;
        }
        // Check end guard elements aren't wildly off
        let mut eg_ok = true;
        for k in 0..6 {
            if runs[eg + k].width < mod_e * 0.45 || runs[eg + k].width > mod_e * 1.60 {
                eg_ok = false;
                break;
            }
        }
        if !eg_ok || runs[eg + 6].is_bar || runs[eg + 6].width < mod_e * 4.5 {
            continue;
        }

        let avg_b_end = (runs[eg + 1].width + runs[eg + 3].width + runs[eg + 5].width) / 3.0;
        let avg_s_end = (runs[eg].width + runs[eg + 2].width + runs[eg + 4].width) / 3.0;
        let bias_e = (0.5 * (avg_b_end - avg_s_end)).clamp(-mod_e * 0.45, mod_e * 0.45);
        let bias = 0.5 * (bias_s + bias_e);
        let avg_mod = 0.5 * (mod_s + mod_e);

        let mut mid_digits = [0u8; 6];
        let mut mask = 0u8;
        let mut err_sum = 0.0f32;
        let mut ok = true;
        for k in 0..6 {
            let base = i + 3 + k * 4;
            let w = [
                runs[base].width,
                runs[base + 1].width,
                runs[base + 2].width,
                runs[base + 3].width,
            ];
            let sum_w = w[0] + w[1] + w[2] + w[3];
            if (sum_w / 7.0 - avg_mod).abs() > avg_mod * 0.32 {
                ok = false;
                break;
            }
            let Some((d, par, err)) = decode_ean_digit_e2e(w, false, bias) else {
                ok = false;
                break;
            };
            mid_digits[k] = d;
            if par == EanParity::G {
                mask |= 1 << (5 - k);
            }
            err_sum += err;
        }
        if !ok || (err_sum / 6.0) > 0.42 {
            continue;
        }
        let Some((ns, check)) = upce_from_parity(mask) else {
            continue;
        };
        let upce = [
            ns,
            mid_digits[0],
            mid_digits[1],
            mid_digits[2],
            mid_digits[3],
            mid_digits[4],
            mid_digits[5],
            check,
        ];
        let expanded = expand_upce_to_upca(&upce);
        if !verify_ean_upc_checksum(&expanded) {
            continue;
        }
        let payload: String = upce.iter().map(|&d| (b'0' + d) as char).collect();
        let conf = (1.0 - (err_sum / 6.0) / 1.5).clamp(0.45, 0.99);
        let start_pos = runs[i].start;
        let end_pos = runs[eg + 5].start + runs[eg + 5].width;
        let cand = RawDecode {
            raw_bytes: payload.as_bytes().to_vec(),
            payload,
            symbology: Symbology::UpcE,
            confidence: conf,
            gs1_elements: Vec::new(),
            start_pos,
            end_pos,
            module_width_samples: avg_mod,
        };
        if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
            best = Some(cand);
        }
    }
    best
}

// ============================================================================
// Code 128 & GS1-128 (4-E2E Invariant Decoder + Mod-103)
// ============================================================================

fn decode_code128_symbol_e2e(w: [f32; 6]) -> Option<(u8, f32)> {
    let total: f32 = w.iter().sum();
    if total < 4.0 {
        return None;
    }
    let scale = 11.0 / total;
    let e = [
        (w[0] + w[1]) * scale,
        (w[1] + w[2]) * scale,
        (w[2] + w[3]) * scale,
        (w[3] + w[4]) * scale,
    ];

    let mut best_sym = 0u8;
    let mut best_err = f32::INFINITY;

    for (sym, &pat) in CODE128_PATTERNS.iter().enumerate() {
        let pe = pattern_e2e(pat);
        let err = (e[0] - pe[0] as f32).abs()
            + (e[1] - pe[1] as f32).abs()
            + (e[2] - pe[2] as f32).abs()
            + (e[3] - pe[3] as f32).abs();
        if err < best_err {
            best_err = err;
            best_sym = sym as u8;
        }
    }

    if best_err <= 1.20 {
        Some((best_sym, best_err))
    } else {
        None
    }
}

fn match_code128_stop(runs: &[Run], idx: usize, expected_mod: f32) -> bool {
    if idx + 6 >= runs.len() || !runs[idx].is_bar {
        return false;
    }
    let total: f32 = (0..7).map(|k| runs[idx + k].width).sum();
    let mod_w = total / 13.0;
    if (mod_w - expected_mod).abs() > expected_mod * 0.40 {
        return false;
    }
    let scale = 13.0 / total;
    // Check 5 E2E pairs on the 7-element stop pattern [2, 3, 3, 1, 1, 1, 2]
    let mut err = 0.0f32;
    for k in 0..5 {
        let obs = (runs[idx + k].width + runs[idx + k + 1].width) * scale;
        let exp = (CODE128_STOP[k] + CODE128_STOP[k + 1]) as f32;
        err += (obs - exp).abs();
    }
    err <= 1.8
}

fn decode_code128(runs: &[Run]) -> Option<RawDecode> {
    // Min Code 128: qz + start(6) + 1 data(6) + check(6) + stop(7) + qz = 27 runs
    if runs.len() < 27 {
        return None;
    }
    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - 25) {
        if !runs[i].is_bar || runs[i - 1].is_bar {
            continue;
        }
        let w = [
            runs[i].width,
            runs[i + 1].width,
            runs[i + 2].width,
            runs[i + 3].width,
            runs[i + 4].width,
            runs[i + 5].width,
        ];
        let start_total: f32 = w.iter().sum();
        let mod_w = start_total / 11.0;
        if mod_w < 0.7 || runs[i - 1].width < mod_w * 3.0 {
            continue;
        }
        let Some((start_sym, start_err)) = decode_code128_symbol_e2e(w) else {
            continue;
        };
        if !matches!(start_sym, CODE_START_A | CODE_START_B | CODE_START_C) {
            continue;
        }

        let mut codes = Vec::with_capacity(32);
        codes.push(start_sym);
        let mut err_sum = start_err;
        let mut cur_mod = mod_w;
        let mut pos = i + 6;
        let mut found_stop = false;

        while pos + 6 < runs.len() {
            if codes.len() >= 3 && match_code128_stop(runs, pos, cur_mod) {
                // Verify trailing quiet zone
                if pos + 7 < runs.len() && !runs[pos + 7].is_bar && runs[pos + 7].width >= cur_mod * 2.5
                {
                    found_stop = true;
                    break;
                }
            }
            if pos + 5 >= runs.len() {
                break;
            }
            let sw = [
                runs[pos].width,
                runs[pos + 1].width,
                runs[pos + 2].width,
                runs[pos + 3].width,
                runs[pos + 4].width,
                runs[pos + 5].width,
            ];
            let sym_mod = sw.iter().sum::<f32>() / 11.0;
            if (sym_mod - cur_mod).abs() > cur_mod * 0.45 {
                break;
            }
            let Some((sym, err)) = decode_code128_symbol_e2e(sw) else {
                break;
            };
            if matches!(sym, CODE_START_A | CODE_START_B | CODE_START_C) {
                break;
            }
            codes.push(sym);
            err_sum += err;
            cur_mod = 0.7 * cur_mod + 0.3 * sym_mod;
            pos += 6;
            if codes.len() > 80 {
                break;
            }
        }

        if !found_stop || codes.len() < 3 {
            continue;
        }

        let Some(decoded) = decode_code128_symbols(&codes) else {
            continue;
        };

        let mean_err = err_sum / codes.len() as f32;
        let max_mean_err = if codes.len() <= 6 { 0.55 } else { 0.72 };
        if mean_err > max_mean_err {
            continue;
        }
        let conf = (1.0 - mean_err / 1.4).clamp(0.45, 0.99);
        let gs1_elements = if decoded.is_gs1 {
            parse_gs1(&decoded.text)
        } else {
            Vec::new()
        };
        let symbology = if decoded.is_gs1 {
            Symbology::Gs1128
        } else {
            Symbology::Code128
        };
        let start_pos = runs[i].start;
        let end_pos = runs[pos + 6].start + runs[pos + 6].width;
        let cand = RawDecode {
            payload: decoded.text,
            raw_bytes: decoded.raw_bytes,
            symbology,
            confidence: conf,
            gs1_elements,
            start_pos,
            end_pos,
            module_width_samples: cur_mod,
        };
        if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
            best = Some(cand);
        }
    }

    best
}

// ============================================================================
// Code 93 (4-E2E Invariant Decoder + Dual Mod-47 C & K)
// ============================================================================

fn decode_code93_symbol_e2e(w: [f32; 6]) -> Option<(u8, f32)> {
    let total: f32 = w.iter().sum();
    if total < 3.5 {
        return None;
    }
    let scale = 9.0 / total;
    let e = [
        (w[0] + w[1]) * scale,
        (w[1] + w[2]) * scale,
        (w[2] + w[3]) * scale,
        (w[3] + w[4]) * scale,
    ];

    let mut best_sym = 0u8;
    let mut best_err = f32::INFINITY;
    for (sym, &pat) in CODE93_PATTERNS.iter().enumerate() {
        let pe = code93_e2e(pat);
        let err = (e[0] - pe[0] as f32).abs()
            + (e[1] - pe[1] as f32).abs()
            + (e[2] - pe[2] as f32).abs()
            + (e[3] - pe[3] as f32).abs();
        if err < best_err {
            best_err = err;
            best_sym = sym as u8;
        }
    }
    if best_err <= 1.25 {
        Some((best_sym, best_err))
    } else {
        None
    }
}

fn decode_code93(runs: &[Run]) -> Option<RawDecode> {
    // qz + start(6) + >=1 data(6) + C(6) + K(6) + stop(6) + term bar(1) + qz = 33 runs
    if runs.len() < 33 {
        return None;
    }
    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - 31) {
        if !runs[i].is_bar || runs[i - 1].is_bar {
            continue;
        }
        let w = [
            runs[i].width,
            runs[i + 1].width,
            runs[i + 2].width,
            runs[i + 3].width,
            runs[i + 4].width,
            runs[i + 5].width,
        ];
        let mod_w = w.iter().sum::<f32>() / 9.0;
        if mod_w < 0.7 || runs[i - 1].width < mod_w * 3.0 {
            continue;
        }
        let Some((sym, start_err)) = decode_code93_symbol_e2e(w) else {
            continue;
        };
        if sym != CODE93_START_STOP {
            continue;
        }

        let mut values = Vec::with_capacity(32);
        let mut err_sum = start_err;
        let mut cur_mod = mod_w;
        let mut pos = i + 6;
        let mut found_stop = false;

        while pos + 7 < runs.len() {
            let sw = [
                runs[pos].width,
                runs[pos + 1].width,
                runs[pos + 2].width,
                runs[pos + 3].width,
                runs[pos + 4].width,
                runs[pos + 5].width,
            ];
            let sym_mod = sw.iter().sum::<f32>() / 9.0;
            if (sym_mod - cur_mod).abs() > cur_mod * 0.45 {
                break;
            }
            let Some((s, err)) = decode_code93_symbol_e2e(sw) else {
                break;
            };
            if s == CODE93_START_STOP {
                // Must be followed by 1-module termination bar + quiet zone
                let term = runs[pos + 6];
                let qz = runs[pos + 7];
                if term.is_bar
                    && term.width <= cur_mod * 2.2
                    && !qz.is_bar
                    && qz.width >= cur_mod * 2.5
                {
                    found_stop = true;
                }
                break;
            }
            values.push(s);
            err_sum += err;
            cur_mod = 0.7 * cur_mod + 0.3 * sym_mod;
            pos += 6;
            if values.len() > 80 {
                break;
            }
        }

        if !found_stop || values.len() < 3 {
            continue;
        }
        let Some(payload) = decode_code93_values(&values) else {
            continue;
        };
        let conf = (1.0 - (err_sum / (values.len() + 1) as f32) / 1.4).clamp(0.45, 0.99);
        let start_pos = runs[i].start;
        let end_pos = runs[pos + 6].start + runs[pos + 6].width;
        let cand = RawDecode {
            raw_bytes: payload.as_bytes().to_vec(),
            payload,
            symbology: Symbology::Code93,
            confidence: conf,
            gs1_elements: Vec::new(),
            start_pos,
            end_pos,
            module_width_samples: cur_mod,
        };
        if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
            best = Some(cand);
        }
    }
    best
}

// ============================================================================
// Code 39 (Ink-Spread-Compensated Wide/Narrow + Strict Quiet Zones)
// ============================================================================

/// Classify 9 alternating `[b, s, b, s, b, s, b, s, b]` runs into a 9-bit Code 39 mask
/// (exactly 3 wide elements, 6 narrow elements).
fn classify_code39_char(runs: &[Run], idx: usize, ink_bias: f32) -> Option<(u16, f32, f32)> {
    if idx + 8 >= runs.len() || !runs[idx].is_bar {
        return None;
    }
    let mut adj = [(0.0f32, 0usize); 9];
    for k in 0..9 {
        let w = if k % 2 == 0 {
            (runs[idx + k].width - ink_bias).max(0.1)
        } else {
            (runs[idx + k].width + ink_bias).max(0.1)
        };
        adj[k] = (w, k);
    }
    adj.sort_by(|a, b| a.0.total_cmp(&b.0));

    // Bottom 6 are narrow, top 3 are wide. Require crisp wide/narrow separation!
    let max_narrow = adj[5].0;
    let min_wide = adj[6].0;
    if min_wide < max_narrow * 1.42 {
        return None;
    }
    let avg_narrow: f32 = adj[..6].iter().map(|x| x.0).sum::<f32>() / 6.0;
    let avg_wide: f32 = adj[6..].iter().map(|x| x.0).sum::<f32>() / 3.0;
    let ratio = avg_wide / avg_narrow.max(0.01);
    if !(1.65..=4.2).contains(&ratio) {
        return None;
    }
    // Check internal consistency of narrow and wide groups
    if adj[0].0 < avg_narrow * 0.45 || adj[8].0 > avg_wide * 1.65 {
        return None;
    }

    let mut mask = 0u16;
    for &(_, pos) in &adj[6..] {
        mask |= 1 << (8 - pos);
    }
    let sep_quality = ((min_wide / max_narrow) - 1.4).clamp(0.0, 1.0);
    Some((mask, avg_narrow, sep_quality))
}

fn decode_code39(runs: &[Run], require_mod43: bool) -> Option<RawDecode> {
    // Min: qz + *(9) + sp(1) + 2 data(20) + *(9) + qz = 41 runs
    if runs.len() < 41 {
        return None;
    }
    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - 39) {
        if !runs[i].is_bar || runs[i - 1].is_bar {
            continue;
        }
        // Estimate ink bias from candidate Start `*` (`010010100`: wide at pos 1(s), 4(b), 6(b); narrow bars 0,2,8; narrow spaces 3,5,7)
        let narrow_b = (runs[i].width + runs[i + 2].width + runs[i + 8].width) / 3.0;
        let narrow_s = (runs[i + 3].width + runs[i + 5].width + runs[i + 7].width) / 3.0;
        let est_narrow = 0.5 * (narrow_b + narrow_s);
        if est_narrow < 0.7 {
            continue;
        }
        let ink_bias = (0.5 * (narrow_b - narrow_s)).clamp(-est_narrow * 0.45, est_narrow * 0.45);

        let Some((start_mask, mut cur_narrow, mut qual_sum)) = classify_code39_char(runs, i, ink_bias)
        else {
            continue;
        };
        if start_mask != CODE39_START_STOP_MASK {
            continue;
        }
        // Strict left quiet zone (>= 5x narrow width) to prevent false positives!
        if runs[i - 1].width < cur_narrow * 4.5 {
            continue;
        }

        let mut chars = Vec::with_capacity(32);
        let mut pos = i + 9;
        let mut found_stop = false;

        while pos + 9 < runs.len() {
            // Inter-character narrow space
            let ics = runs[pos];
            if ics.is_bar || (ics.width + ink_bias) > cur_narrow * 2.4 {
                break;
            }
            pos += 1;
            let Some((mask, ch_narrow, q)) = classify_code39_char(runs, pos, ink_bias) else {
                break;
            };
            if (ch_narrow - cur_narrow).abs() > cur_narrow * 0.45 {
                break;
            }
            cur_narrow = 0.7 * cur_narrow + 0.3 * ch_narrow;
            qual_sum += q;

            if mask == CODE39_START_STOP_MASK {
                // Verify strict right quiet zone
                if pos + 9 < runs.len()
                    && !runs[pos + 9].is_bar
                    && runs[pos + 9].width >= cur_narrow * 4.5
                {
                    found_stop = true;
                }
                break;
            }
            let Some(ch) = decode_code39_mask(mask) else {
                break;
            };
            chars.push(ch);
            pos += 9;
            if chars.len() > 64 {
                break;
            }
        }

        if !found_stop || chars.len() < 2 {
            continue;
        }
        if require_mod43 {
            if !verify_code39_mod43(&chars) {
                continue;
            }
            chars.pop();
        }
        if chars.is_empty() {
            continue;
        }

        let payload = String::from_utf8(chars.clone()).ok()?;
        let conf = (0.55 + 0.40 * (qual_sum / (chars.len() + 2) as f32)).clamp(0.50, 0.96);
        let start_pos = runs[i].start;
        let end_pos = runs[pos + 8].start + runs[pos + 8].width;
        let cand = RawDecode {
            payload,
            raw_bytes: chars,
            symbology: Symbology::Code39,
            confidence: conf,
            gs1_elements: Vec::new(),
            start_pos,
            end_pos,
            module_width_samples: cur_narrow,
        };
        if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
            best = Some(cand);
        }
    }
    best
}

// ============================================================================
// ITF & ITF-14 (Independent Bar/Space Classification = 100% Ink-Spread Invariant!)
// ============================================================================

/// Classify 5 same-polarity widths (either 5 bars OR 5 spaces) into a 5-bit 2-of-5 mask.
fn classify_itf_five(w: [f32; 5]) -> Option<(u8, f32, f32)> {
    let mut indexed = [(0.0f32, 0usize); 5];
    for k in 0..5 {
        indexed[k] = (w[k], k);
    }
    indexed.sort_by(|a, b| a.0.total_cmp(&b.0));

    let max_narrow = indexed[2].0;
    let min_wide = indexed[3].0;
    if min_wide < max_narrow * 1.42 {
        return None;
    }
    let avg_narrow = (indexed[0].0 + indexed[1].0 + indexed[2].0) / 3.0;
    let avg_wide = 0.5 * (indexed[3].0 + indexed[4].0);
    let ratio = avg_wide / avg_narrow.max(0.01);
    if !(1.60..=4.2).contains(&ratio) {
        return None;
    }
    if indexed[0].0 < avg_narrow * 0.45 || indexed[4].0 > avg_wide * 1.65 {
        return None;
    }
    let mut mask = 0u8;
    mask |= 1 << (4 - indexed[3].1);
    mask |= 1 << (4 - indexed[4].1);
    let digit = decode_itf_mask(mask)?;
    let q = ((min_wide / max_narrow) - 1.4).clamp(0.0, 1.0);
    Some((digit, avg_narrow, q))
}

fn decode_itf(runs: &[Run], min_digits: usize) -> Option<RawDecode> {
    let min_pairs = (min_digits / 2).max(3);
    // qz + start(4) + pairs*10 + stop(3) + qz
    let min_runs = 2 + 4 + min_pairs * 10 + 3;
    if runs.len() < min_runs {
        return None;
    }
    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - min_runs + 2) {
        if !runs[i].is_bar || runs[i - 1].is_bar {
            continue;
        }
        // Start pattern: [N bar, N space, N bar, N space]
        let b0 = runs[i].width;
        let s0 = runs[i + 1].width;
        let b1 = runs[i + 2].width;
        let s1 = runs[i + 3].width;
        let avg_b = 0.5 * (b0 + b1);
        let avg_s = 0.5 * (s0 + s1);
        let narrow = 0.5 * (avg_b + avg_s);
        if narrow < 0.7 {
            continue;
        }
        // Both start bars must match, both start spaces must match
        if (b0 - b1).abs() > avg_b * 0.55 || (s0 - s1).abs() > avg_s * 0.55 {
            continue;
        }
        // Strict left quiet zone (>= 5x narrow width)
        if runs[i - 1].width < narrow * 5.0 {
            continue;
        }

        let mut digits = Vec::with_capacity(24);
        let mut cur_narrow_b = avg_b;
        let mut cur_narrow_s = avg_s;
        let mut qual_sum = 0.0f32;
        let mut pos = i + 4;
        let mut found_stop = false;

        while pos + 3 < runs.len() {
            // Check Stop pattern: [W bar, N space, N bar] + strict right quiet zone
            if digits.len() >= min_pairs * 2 {
                let sb0 = runs[pos].width;
                let ss0 = runs[pos + 1].width;
                let sb1 = runs[pos + 2].width;
                let qz = runs[pos + 3];
                if !qz.is_bar
                    && sb0 > sb1 * 1.45
                    && (sb1 - cur_narrow_b).abs() <= cur_narrow_b * 0.55
                    && (ss0 - cur_narrow_s).abs() <= cur_narrow_s * 0.55
                    && qz.width >= 0.5 * (cur_narrow_b + cur_narrow_s) * 5.0
                {
                    found_stop = true;
                    break;
                }
            }

            if pos + 9 >= runs.len() {
                break;
            }
            let bars = [
                runs[pos].width,
                runs[pos + 2].width,
                runs[pos + 4].width,
                runs[pos + 6].width,
                runs[pos + 8].width,
            ];
            let spaces = [
                runs[pos + 1].width,
                runs[pos + 3].width,
                runs[pos + 5].width,
                runs[pos + 7].width,
                runs[pos + 9].width,
            ];
            let Some((d_bar, nb, qb)) = classify_itf_five(bars) else {
                break;
            };
            let Some((d_spc, ns, qs)) = classify_itf_five(spaces) else {
                break;
            };
            if (nb - cur_narrow_b).abs() > cur_narrow_b * 0.50
                || (ns - cur_narrow_s).abs() > cur_narrow_s * 0.50
            {
                break;
            }
            cur_narrow_b = 0.7 * cur_narrow_b + 0.3 * nb;
            cur_narrow_s = 0.7 * cur_narrow_s + 0.3 * ns;
            digits.push(d_bar);
            digits.push(d_spc);
            qual_sum += 0.5 * (qb + qs);
            pos += 10;
            if digits.len() > 40 {
                break;
            }
        }

        if !found_stop || digits.len() < min_pairs * 2 {
            continue;
        }
        let symbology = if verify_itf14(&digits) {
            Symbology::Itf14
        } else {
            Symbology::Itf
        };
        let payload: String = digits.iter().map(|&d| (b'0' + d) as char).collect();
        let conf = (0.55 + 0.40 * (qual_sum / (digits.len() / 2) as f32)).clamp(0.50, 0.96);
        let start_pos = runs[i].start;
        let end_pos = runs[pos + 2].start + runs[pos + 2].width;
        let cand = RawDecode {
            raw_bytes: payload.as_bytes().to_vec(),
            payload,
            symbology,
            confidence: conf,
            gs1_elements: Vec::new(),
            start_pos,
            end_pos,
            module_width_samples: 0.5 * (cur_narrow_b + cur_narrow_s),
        };
        if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
            best = Some(cand);
        }
    }
    best
}

// ============================================================================
// Codabar (Independent Bar/Space Classification + A/B/C/D Guard Verification)
// ============================================================================

fn classify_codabar_char(runs: &[Run], idx: usize) -> Option<(u8, f32, f32)> {
    if idx + 6 >= runs.len() || !runs[idx].is_bar {
        return None;
    }
    let bars = [
        runs[idx].width,
        runs[idx + 2].width,
        runs[idx + 4].width,
        runs[idx + 6].width,
    ];
    let spaces = [runs[idx + 1].width, runs[idx + 3].width, runs[idx + 5].width];

    let b_min = bars.iter().copied().fold(f32::INFINITY, f32::min);
    let b_max = bars.iter().copied().fold(0.0f32, f32::max);
    let s_min = spaces.iter().copied().fold(f32::INFINITY, f32::min);
    let s_max = spaces.iter().copied().fold(0.0f32, f32::max);

    if b_min < 0.5 || s_min < 0.5 {
        return None;
    }

    // Threshold midpoint between narrow & wide within each polarity (if wide exists in that polarity)
    let b_thresh = if b_max > b_min * 1.55 {
        0.5 * (b_min + b_max)
    } else {
        b_max * 1.5
    };
    let s_thresh = if s_max > s_min * 1.55 {
        0.5 * (s_min + s_max)
    } else {
        s_max * 1.5
    };

    let mut mask = 0u8;
    for k in 0..7 {
        let is_wide = if k % 2 == 0 {
            runs[idx + k].width > b_thresh
        } else {
            runs[idx + k].width > s_thresh
        };
        if is_wide {
            mask |= 1 << (6 - k);
        }
    }
    let ch = decode_codabar_mask(mask)?;
    let narrow = 0.5 * (b_min + s_min);
    let ratio = (b_max / b_min).max(s_max / s_min);
    if !(1.55..=4.5).contains(&ratio) {
        return None;
    }
    Some((ch, narrow, (ratio - 1.5).clamp(0.0, 1.0)))
}

fn decode_codabar(runs: &[Run]) -> Option<RawDecode> {
    // qz + start(7) + sp + >=3 data(24) + stop(7) + qz = 41 runs
    if runs.len() < 41 {
        return None;
    }
    let mut best: Option<RawDecode> = None;

    for i in 1..(runs.len() - 39) {
        if !runs[i].is_bar || runs[i - 1].is_bar {
            continue;
        }
        let Some((start_ch, mut cur_narrow, mut qual_sum)) = classify_codabar_char(runs, i) else {
            continue;
        };
        if !is_codabar_start_stop(start_ch) || runs[i - 1].width < cur_narrow * 4.5 {
            continue;
        }

        let mut chars = vec![start_ch];
        let mut pos = i + 7;
        let mut found_stop = false;

        while pos + 7 < runs.len() {
            let ics = runs[pos];
            if ics.is_bar || ics.width > cur_narrow * 3.0 {
                break;
            }
            pos += 1;
            let Some((ch, ch_narrow, q)) = classify_codabar_char(runs, pos) else {
                break;
            };
            if (ch_narrow - cur_narrow).abs() > cur_narrow * 0.50 {
                break;
            }
            cur_narrow = 0.7 * cur_narrow + 0.3 * ch_narrow;
            qual_sum += q;
            chars.push(ch);

            if is_codabar_start_stop(ch) {
                if pos + 7 < runs.len()
                    && !runs[pos + 7].is_bar
                    && runs[pos + 7].width >= cur_narrow * 4.5
                {
                    found_stop = true;
                }
                break;
            }
            pos += 7;
            if chars.len() > 64 {
                break;
            }
        }

        if !found_stop || chars.len() < 5 {
            continue;
        }
        let payload = String::from_utf8(chars.clone()).ok()?;
        let conf = (0.55 + 0.40 * (qual_sum / chars.len() as f32)).clamp(0.50, 0.96);
        let start_pos = runs[i].start;
        let end_pos = runs[pos + 6].start + runs[pos + 6].width;
        let cand = RawDecode {
            payload,
            raw_bytes: chars,
            symbology: Symbology::Codabar,
            confidence: conf,
            gs1_elements: Vec::new(),
            start_pos,
            end_pos,
            module_width_samples: cur_narrow,
        };
        if best.as_ref().is_none_or(|b| cand.confidence > b.confidence) {
            best = Some(cand);
        }
    }
    best
}
