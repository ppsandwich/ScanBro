//! Tier 2: Soft-Decision Probabilistic Decoder (Deformable Blurred Templates + Exact Viterbi).
//!
//! Completely bypasses hard binarization: correlates continuous grayscale reflectance waveforms
//! directly against Gaussian-blurred ideal character templates and solves globally for the
//! maximum-likelihood checksum-valid symbol string via exact Viterbi dynamic programming.

use crate::deconv::{convolve_1d, gaussian_kernel};
use crate::tier1_e2e::RawDecode;
use scanbro_signal::{estimate_blur_sigma, find_active_bar_span, sample_1d_linear};
use scanbro_symbologies::ean_upc::{
    encode_ean13, encode_ean8, ideal_digit_modules, verify_ean_upc_checksum, EanParity,
    EAN13_PARITY_MASKS,
};
use scanbro_types::Symbology;

/// Per-slot continuous log-likelihood table for EAN-13 (can be accumulated across frames in Stage 5!).
#[derive(Debug, Clone)]
pub struct Ean13LlrGrid {
    /// Log-likelihood score for left slot `0..6`, digit `0..10` under L parity.
    pub left_l: [[f32; 10]; 6],
    /// Log-likelihood score for left slot `0..6`, digit `0..10` under G parity.
    pub left_g: [[f32; 10]; 6],
    /// Log-likelihood score for right slot `0..6`, digit `0..10` under R parity.
    pub right_r: [[f32; 10]; 6],
    pub start_pos: f32,
    pub end_pos: f32,
    pub mod_w: f32,
    pub blur_sigma_samples: f32,
    pub guard_corr: f32,
    pub frames_accumulated: u8,
}

impl Ean13LlrGrid {
    /// Accumulate another frame's LLR grid into this one (Stage 5 multi-frame soft LLR combining).
    pub fn accumulate(&mut self, other: &Ean13LlrGrid) {
        for s in 0..6 {
            for d in 0..10 {
                self.left_l[s][d] += other.left_l[s][d];
                self.left_g[s][d] += other.left_g[s][d];
                self.right_r[s][d] += other.right_r[s][d];
            }
        }
        self.guard_corr = 0.5 * (self.guard_corr + other.guard_corr);
        self.frames_accumulated = self.frames_accumulated.saturating_add(other.frames_accumulated);
    }
}

/// Samples per module used internally for blurred template matching.
const SUB: usize = 4;

/// Attempt Tier 2 soft-decision blurred-template Viterbi decoding on an EAN-13 / UPC-A waveform
/// (evaluating both forward and reversed scanline orientations).
pub fn decode_ean13_soft_viterbi(sig: &[f32], upca_as_12: bool) -> Option<RawDecode> {
    if let Some(d) = decode_ean13_soft_one_dir(sig, upca_as_12) {
        return Some(d);
    }
    let rev: Vec<f32> = sig.iter().rev().copied().collect();
    decode_ean13_soft_one_dir(&rev, upca_as_12)
}

/// Compute an `Ean13LlrGrid` for a waveform (for single-frame decode or Stage 5 multi-frame accumulation).
pub fn compute_ean13_llr_grid(sig: &[f32]) -> Option<Ean13LlrGrid> {
    if sig.len() < 120 {
        return None;
    }
    let sigma_est = estimate_blur_sigma(sig).clamp(0.5, 8.0);
    compute_ean13_llr_grid_with_sigma(sig, sigma_est)
}

fn compute_ean13_llr_grid_with_sigma(sig: &[f32], sigma_est: f32) -> Option<Ean13LlrGrid> {
    let (start_pos, end_pos, guard_corr) = locate_ean_guards_soft(sig, 95.0, sigma_est)?;
    if guard_corr < 0.48 {
        return None;
    }
    let mod_w = (end_pos - start_pos) / 95.0;
    if mod_w < 1.15 {
        return None;
    }
    let sigma_mod = sigma_est / mod_w;
    if sigma_mod > 1.38 {
        return None;
    }
    if !has_real_barcode_structure(sig, start_pos, end_pos, mod_w, 12) {
        return None;
    }

    let sigma_mod = sigma_mod.clamp(0.15, 1.38);
    let kernel = gaussian_kernel(sigma_mod * SUB as f32);

    // Precompute blurred 7-module templates (length 7*SUB = 28) for L, G, R digits
    let tpl_l = build_digit_templates(false, EanParity::L, &kernel);
    let tpl_g = build_digit_templates(false, EanParity::G, &kernel);
    let tpl_r = build_digit_templates(true, EanParity::L, &kernel);

    let mut left_l = [[0.0f32; 10]; 6];
    let mut left_g = [[0.0f32; 10]; 6];
    let mut right_r = [[0.0f32; 10]; 6];

    // Evaluate deformable shifts in [-0.25, +0.25] modules to absorb residual skew/jitter
    let shifts = [-0.25f32, 0.0, 0.25];
    let mut obs = [0.0f32; 7 * SUB];

    for slot in 0..6 {
        let base_mod = 3.0 + (slot as f32) * 7.0;
        let mut best_l = [f32::NEG_INFINITY; 10];
        let mut best_g = [f32::NEG_INFINITY; 10];

        for &sh in &shifts {
            sample_slot(sig, start_pos + (base_mod + sh) * mod_w, mod_w, &mut obs);
            for d in 0..10 {
                let ll = neg_mse_score(&obs, &tpl_l[d]);
                if ll > best_l[d] {
                    best_l[d] = ll;
                }
                let lg = neg_mse_score(&obs, &tpl_g[d]);
                if lg > best_g[d] {
                    best_g[d] = lg;
                }
            }
        }
        left_l[slot] = best_l;
        left_g[slot] = best_g;
    }

    for slot in 0..6 {
        let base_mod = 50.0 + (slot as f32) * 7.0;
        let mut best_r = [f32::NEG_INFINITY; 10];

        for &sh in &shifts {
            sample_slot(sig, start_pos + (base_mod + sh) * mod_w, mod_w, &mut obs);
            for d in 0..10 {
                let lr = neg_mse_score(&obs, &tpl_r[d]);
                if lr > best_r[d] {
                    best_r[d] = lr;
                }
            }
        }
        right_r[slot] = best_r;
    }

    Some(Ean13LlrGrid {
        left_l,
        left_g,
        right_r,
        start_pos,
        end_pos,
        mod_w,
        blur_sigma_samples: sigma_est,
        guard_corr,
        frames_accumulated: 1,
    })
}

/// Solve an `Ean13LlrGrid` via exact Viterbi DP constrained by L/G parity + Mod-10 checksum.
/// Returns `(digits, best_score, margin_over_second_best)`.
pub fn solve_ean13_viterbi(grid: &Ean13LlrGrid) -> Option<([u8; 13], f32, f32)> {
    // EAN-13 Mod-10 checksum: sum_{i=0..13} w_i * d_i == 0 (mod 10),
    // where w = [1, 3, 1, 3, 1, 3, 1, 3, 1, 3, 1, 3, 1]
    const WEIGHTS: [usize; 12] = [3, 1, 3, 1, 3, 1, 3, 1, 3, 1, 3, 1];

    let mut best_digits = [0u8; 13];
    let mut best_score = f32::NEG_INFINITY;
    let mut second_score = f32::NEG_INFINITY;

    for d0 in 0..10usize {
        let mask = EAN13_PARITY_MASKS[d0];
        let mut dp = [f32::NEG_INFINITY; 10];
        let mut dp2 = [f32::NEG_INFINITY; 10];
        let mut parent_rem = [[0u8; 10]; 12];
        let mut parent_dig = [[0u8; 10]; 12];

        dp[d0 % 10] = 0.0;

        for step in 0..12usize {
            let mut next_dp = [f32::NEG_INFINITY; 10];
            let mut next_dp2 = [f32::NEG_INFINITY; 10];
            let scores: &[f32; 10] = if step < 6 {
                let is_g = ((mask >> (5 - step)) & 1) != 0;
                if is_g {
                    &grid.left_g[step]
                } else {
                    &grid.left_l[step]
                }
            } else {
                &grid.right_r[step - 6]
            };
            let w = WEIGHTS[step];

            for prev_rem in 0..10usize {
                if !dp[prev_rem].is_finite() {
                    continue;
                }
                for d in 0..10usize {
                    let rem = (prev_rem + w * d) % 10;
                    let cand = dp[prev_rem] + scores[d];
                    if cand > next_dp[rem] {
                        next_dp2[rem] = next_dp[rem];
                        next_dp[rem] = cand;
                        parent_rem[step][rem] = prev_rem as u8;
                        parent_dig[step][rem] = d as u8;
                    } else if cand > next_dp2[rem] {
                        next_dp2[rem] = cand;
                    }
                    // Also propagate previous 2nd best
                    if dp2[prev_rem].is_finite() {
                        let cand2 = dp2[prev_rem] + scores[d];
                        if cand2 > next_dp2[rem] {
                            next_dp2[rem] = cand2;
                        }
                    }
                }
            }
            dp = next_dp;
            dp2 = next_dp2;
        }

        let sc = dp[0];
        let sc2 = dp2[0];
        if sc > best_score {
            second_score = second_score.max(best_score).max(sc2);
            best_score = sc;
            let mut rem = 0usize;
            best_digits[0] = d0 as u8;
            for step in (0..12).rev() {
                best_digits[step + 1] = parent_dig[step][rem];
                rem = parent_rem[step][rem] as usize;
            }
        } else if sc > second_score {
            second_score = sc;
        }
    }

    if !best_score.is_finite() || !verify_ean_upc_checksum(&best_digits) {
        return None;
    }
    let margin = if second_score.is_finite() {
        best_score - second_score
    } else {
        1.0
    };
    Some((best_digits, best_score, margin))
}

fn decode_ean13_soft_one_dir(sig: &[f32], upca_as_12: bool) -> Option<RawDecode> {
    if sig.len() < 120 {
        return None;
    }
    let base_sigma = estimate_blur_sigma(sig).clamp(0.5, 8.0);
    let mut best_cand: Option<(RawDecode, f32)> = None;

    for &scale in &[1.0f32, 0.65, 1.35] {
        let sigma = (base_sigma * scale).clamp(0.4, 8.0);
        let Some(grid) = compute_ean13_llr_grid_with_sigma(sig, sigma) else {
            continue;
        };
        let Some((digits, _score, margin)) = solve_ean13_viterbi(&grid) else {
            continue;
        };
        if margin <= 1e-4 {
            continue;
        }

        let ean_str: String = digits.iter().map(|&d| (b'0' + d) as char).collect();
        let Ok(encoded) = encode_ean13(&ean_str) else {
            continue;
        };
        let (full_corr, left_corr, right_corr) = verify_full_ean_reconstruction(
            sig,
            &encoded,
            11,
            95,
            grid.start_pos,
            grid.mod_w,
            grid.blur_sigma_samples,
        );
        // Strict Zero-Misread Gate: BOTH left half AND right half must match closely!
        // Under extreme blur where amplitude shrinks, accept smaller absolute MSE margin only
        // when the full-symbol & per-half Pearson reconstruction correlation is near-exact (>= 0.94).
        let strong_exact = full_corr >= 0.94 && left_corr >= 0.91 && right_corr >= 0.91;
        let standard_ok =
            margin >= 0.22 && full_corr >= 0.88 && left_corr >= 0.85 && right_corr >= 0.85;
        if !strong_exact && !standard_ok {
            continue;
        }

        let (symbology, payload) = if upca_as_12 && digits[0] == 0 {
            (Symbology::UpcA, ean_str[1..].to_string())
        } else {
            (Symbology::Ean13, ean_str)
        };
        let confidence = (0.60 + 0.38 * ((full_corr - 0.85) / 0.15)).clamp(0.60, 0.96);
        let cand = RawDecode {
            raw_bytes: payload.as_bytes().to_vec(),
            payload,
            symbology,
            confidence,
            gs1_elements: Vec::new(),
            start_pos: grid.start_pos,
            end_pos: grid.end_pos,
            module_width_samples: grid.mod_w,
        };
        if best_cand.as_ref().is_none_or(|(_, bc)| full_corr > *bc) {
            best_cand = Some((cand, full_corr));
        }
    }

    best_cand.map(|(c, _)| c)
}

/// Soft-decision blurred-template Viterbi decoder for EAN-8 (67 modules).
pub fn decode_ean8_soft_viterbi(sig: &[f32]) -> Option<RawDecode> {
    if let Some(d) = decode_ean8_soft_one_dir(sig) {
        return Some(d);
    }
    let rev: Vec<f32> = sig.iter().rev().copied().collect();
    decode_ean8_soft_one_dir(&rev)
}

fn decode_ean8_soft_one_dir(sig: &[f32]) -> Option<RawDecode> {
    if sig.len() < 100 {
        return None;
    }
    let sigma_est = estimate_blur_sigma(sig).clamp(0.5, 6.0);
    let (start_pos, end_pos, guard_corr) = locate_ean_guards_soft(sig, 67.0, sigma_est)?;
    if guard_corr < 0.50 {
        return None;
    }
    let mod_w = (end_pos - start_pos) / 67.0;
    if mod_w < 1.15 {
        return None;
    }
    let sigma_mod = sigma_est / mod_w;
    if sigma_mod > 1.35 || !has_real_barcode_structure(sig, start_pos, end_pos, mod_w, 10) {
        return None;
    }

    let sigma_mod = sigma_mod.clamp(0.15, 1.35);
    let kernel = gaussian_kernel(sigma_mod * SUB as f32);
    let tpl_l = build_digit_templates(false, EanParity::L, &kernel);
    let tpl_r = build_digit_templates(true, EanParity::L, &kernel);

    let shifts = [-0.25f32, 0.0, 0.25];
    let mut obs = [0.0f32; 7 * SUB];
    let mut slot_scores = [[f32::NEG_INFINITY; 10]; 8];

    for slot in 0..8 {
        let base_mod = if slot < 4 {
            3.0 + (slot as f32) * 7.0
        } else {
            36.0 + ((slot - 4) as f32) * 7.0
        };
        let tpls = if slot < 4 { &tpl_l } else { &tpl_r };
        for &sh in &shifts {
            sample_slot(sig, start_pos + (base_mod + sh) * mod_w, mod_w, &mut obs);
            for d in 0..10 {
                let s = neg_mse_score(&obs, &tpls[d]);
                if s > slot_scores[slot][d] {
                    slot_scores[slot][d] = s;
                }
            }
        }
    }

    // Exact Mod-10 Viterbi over 8 digits: weights [3, 1, 3, 1, 3, 1, 3, 1]
    const W8: [usize; 8] = [3, 1, 3, 1, 3, 1, 3, 1];
    let mut dp = [f32::NEG_INFINITY; 10];
    let mut dp2 = [f32::NEG_INFINITY; 10];
    let mut parent_rem = [[0u8; 10]; 8];
    let mut parent_dig = [[0u8; 10]; 8];
    dp[0] = 0.0;

    for step in 0..8 {
        let mut next_dp = [f32::NEG_INFINITY; 10];
        let mut next_dp2 = [f32::NEG_INFINITY; 10];
        for pr in 0..10 {
            if !dp[pr].is_finite() {
                continue;
            }
            for d in 0..10 {
                let rem = (pr + W8[step] * d) % 10;
                let cand = dp[pr] + slot_scores[step][d];
                if cand > next_dp[rem] {
                    next_dp2[rem] = next_dp[rem];
                    next_dp[rem] = cand;
                    parent_rem[step][rem] = pr as u8;
                    parent_dig[step][rem] = d as u8;
                } else if cand > next_dp2[rem] {
                    next_dp2[rem] = cand;
                }
            }
        }
        dp = next_dp;
        dp2 = next_dp2;
    }

    if !dp[0].is_finite() || (dp2[0].is_finite() && dp[0] - dp2[0] < 0.08) {
        return None;
    }

    let mut digits = [0u8; 8];
    let mut rem = 0usize;
    for step in (0..8).rev() {
        digits[step] = parent_dig[step][rem];
        rem = parent_rem[step][rem] as usize;
    }
    if !verify_ean_upc_checksum(&digits) {
        return None;
    }

    let payload: String = digits.iter().map(|&d| (b'0' + d) as char).collect();
    let (corr, left_c, right_c) = verify_full_ean_reconstruction(
        sig,
        &encode_ean8(&payload).ok()?,
        11,
        67,
        start_pos,
        mod_w,
        sigma_est,
    );
    if corr < 0.88 || left_c < 0.84 || right_c < 0.84 {
        return None;
    }

    Some(RawDecode {
        raw_bytes: payload.as_bytes().to_vec(),
        payload,
        symbology: Symbology::Ean8,
        confidence: (0.60 + 0.38 * ((corr - 0.85) / 0.15)).clamp(0.60, 0.96),
        gs1_elements: Vec::new(),
        start_pos,
        end_pos,
        module_width_samples: mod_w,
    })
}

/// Locate exact `(start_pos, end_pos)` of an EAN-13 (`total_mods = 95`) or EAN-8 (`67`) barcode
/// directly in the continuous blurred waveform by optimizing blurred guard-pattern correlation.
fn locate_ean_guards_soft(sig: &[f32], total_mods: f32, sigma_est: f32) -> Option<(f32, f32, f32)> {
    // Under heavy blur, outer 1-module guard bars dip only to ~0.68, so locate outer drop < 0.72!
    let n = sig.len();
    let mut raw_s = 0usize;
    for i in 1..(n - 1) {
        if sig[i] < 0.72 {
            raw_s = i;
            break;
        }
    }
    let mut raw_e = n - 1;
    for i in (1..(n - 1)).rev() {
        if sig[i] < 0.72 {
            raw_e = i;
            break;
        }
    }
    if raw_e <= raw_s + (total_mods * 1.05) as usize {
        let (fs, fe) = find_active_bar_span(sig);
        raw_s = fs;
        raw_e = fe;
    }
    if raw_e <= raw_s + (total_mods * 1.05) as usize {
        return None;
    }

    // Refine initial outer boundaries to exact 0.55 crossings
    let s0 = raw_s as f32;
    let e0 = raw_e as f32;

    let approx_mod = (e0 - s0) / total_mods;
    if approx_mod < 1.1 {
        return None;
    }

    // Build blurred ideal templates strictly on the known guards + guaranteed quiet zones
    // (making zero assumptions about adjacent digit bar/space widths):
    // - Start: 3 modules QZ + `101` (`[sp - 3, sp + 3]`), right boundary = barcode avg (0.5)
    // - Center: `01010` (`[sp + 45, sp + 50]`), both boundaries = barcode avg (0.5)
    // - End: `101` + 3 modules QZ (`[ep - 3, ep + 3]`), left boundary = barcode avg (0.5)
    let sigma_mod = (sigma_est / approx_mod).clamp(0.2, 1.40);
    let kernel = gaussian_kernel(sigma_mod * SUB as f32);

    let start_tpl = blur_binary_slice(&[1.0, 1.0, 1.0, 0.0, 1.0, 0.0], 1.0, 0.5, &kernel);
    let center_tpl = blur_binary_slice(&[1.0, 0.0, 1.0, 0.0, 1.0], 0.5, 0.5, &kernel);
    let end_tpl = blur_binary_slice(&[0.0, 1.0, 0.0, 1.0, 1.0, 1.0], 0.5, 1.0, &kernel);

    let center_offset = (total_mods - 5.0) * 0.5;

    let eval_span = |sp: f32, ep: f32| -> (f32, f32) {
        let mw = (ep - sp) / total_mods;
        if mw < 1.1 {
            return (-10.0, -1.0);
        }
        let mut s_buf = [0.0f32; 6 * SUB];
        let mut c_buf = [0.0f32; 5 * SUB];
        let mut e_buf = [0.0f32; 6 * SUB];
        sample_patch(sig, sp - 3.0 * mw, mw, &mut s_buf);
        sample_patch(sig, sp + center_offset * mw, mw, &mut c_buf);
        sample_patch(sig, ep - 3.0 * mw, mw, &mut e_buf);

        // Optimize pure negative MSE on the outer QZ-to-guard walls (with gentle center-guard tie-breaker).
        // Pure MSE cannot drift into the white quiet zone or get pulled by dark interior bars!
        let mse_s = mse(&s_buf, &start_tpl);
        let mse_c = mse(&c_buf, &center_tpl);
        let mse_e = mse(&e_buf, &end_tpl);
        let obj = -(mse_s + mse_e + 0.35 * mse_c);

        let cs = pearson_corr(&s_buf, &start_tpl);
        let cc = pearson_corr(&c_buf, &center_tpl);
        let ce = pearson_corr(&e_buf, &end_tpl);
        let avg_corr = (cs + cc + ce) / 3.0;

        (obj, avg_corr)
    };

    // Coarse-to-fine 2D search over (start_pos, end_pos) around (s0, e0)
    let mut best_s = s0;
    let mut best_e = e0;
    let (mut best_obj, mut best_corr) = eval_span(s0, e0);

    // Coarse sweep: ±4.0 modules in 0.5-module steps (handles heavy blur edge pullback)
    let step1 = approx_mod * 0.5;
    for ds in -8..=8 {
        for de in -8..=8 {
            let sp = s0 + ds as f32 * step1;
            let ep = e0 + de as f32 * step1;
            let (obj, c) = eval_span(sp, ep);
            if obj > best_obj {
                best_obj = obj;
                best_corr = c;
                best_s = sp;
                best_e = ep;
            }
        }
    }

    // Fine sweep: ±0.6 modules in 0.15-module steps
    let base_s = best_s;
    let base_e = best_e;
    let step2 = approx_mod * 0.15;
    for ds in -4..=4 {
        for de in -4..=4 {
            let sp = base_s + ds as f32 * step2;
            let ep = base_e + de as f32 * step2;
            let (obj, c) = eval_span(sp, ep);
            if obj > best_obj {
                best_obj = obj;
                best_corr = c;
                best_s = sp;
                best_e = ep;
            }
        }
    }

    Some((best_s, best_e, best_corr))
}

/// Render full encoded modules, convolve with estimated blur PSF, and compute Pearson correlation
/// across full symbol, left data half, and right data half independently.
fn verify_full_ean_reconstruction(
    sig: &[f32],
    encoded_bits: &[u8],
    qz_mods: usize,
    total_mods: usize,
    start_pos: f32,
    mod_w: f32,
    sigma_samples: f32,
) -> (f32, f32, f32) {
    let total_len = encoded_bits.len() * SUB;
    let mut ideal = vec![1.0f32; total_len];
    for (m, &bit) in encoded_bits.iter().enumerate() {
        let val = if bit == 1 { 0.0 } else { 1.0 };
        for s in 0..SUB {
            ideal[m * SUB + s] = val;
        }
    }
    let sigma_mod = (sigma_samples / mod_w).clamp(0.15, 2.5);
    let k = gaussian_kernel(sigma_mod * SUB as f32);
    let mut blurred = vec![0.0f32; total_len];
    convolve_1d(&ideal, &k, &mut blurred);

    let active_blurred = &blurred[qz_mods * SUB..(qz_mods + total_mods) * SUB];
    let mut obs = vec![0.0f32; total_mods * SUB];
    sample_patch(sig, start_pos, mod_w, &mut obs);

    let full = pearson_corr(&obs, active_blurred);
    let half_mods = (total_mods - 11) / 2; // 42 for EAN-13, 28 for EAN-8
    let l0 = 3 * SUB;
    let l1 = (3 + half_mods) * SUB;
    let r0 = (3 + half_mods + 5) * SUB;
    let r1 = (3 + 2 * half_mods + 5) * SUB;

    let left = pearson_corr(&obs[l0..l1], &active_blurred[l0..l1]);
    let right = pearson_corr(&obs[r0..r1], &active_blurred[r0..r1]);
    (full, left, right)
}

/// Zero-FP structural guardrail for soft-decision decoding on real-world photos:
/// verifies bright quiet zones on both ends AND sufficient high-frequency bar/space oscillations
/// inside `[start_pos, end_pos]` so smooth photographic walls/shadows cannot masquerade as blurred codes.
fn has_real_barcode_structure(
    sig: &[f32],
    start_pos: f32,
    end_pos: f32,
    mod_w: f32,
    min_oscillations: usize,
) -> bool {
    let n = sig.len();
    // 1. Both outer quiet zones must exist and be clearly bright (mean >= 0.72)
    let lq0 = (start_pos - 3.5 * mod_w).floor() as isize;
    let lq1 = (start_pos - 1.0 * mod_w).floor() as isize;
    let rq0 = (end_pos + 1.0 * mod_w).ceil() as isize;
    let rq1 = (end_pos + 3.5 * mod_w).ceil() as isize;
    if lq0 < 0 || rq1 >= n as isize || lq1 <= lq0 || rq1 <= rq0 {
        return false;
    }
    let l_mean: f32 = sig[lq0 as usize..=lq1 as usize].iter().sum::<f32>()
        / (lq1 - lq0 + 1) as f32;
    let r_mean: f32 = sig[rq0 as usize..=rq1 as usize].iter().sum::<f32>()
        / (rq1 - rq0 + 1) as f32;
    if l_mean < 0.72 || r_mean < 0.72 {
        return false;
    }

    // 2. Count genuine alternating swings (>= 0.055 reflectance swing) inside the symbol body
    let s = (start_pos.max(0.0) as usize).min(n - 1);
    let e = (end_pos.ceil() as usize).min(n - 1);
    if e <= s + 16 {
        return false;
    }
    let mut osc = 0usize;
    let mut seek_high = true;
    let mut ext = sig[s];
    for &v in &sig[(s + 1)..=e] {
        if seek_high {
            if v > ext {
                ext = v;
            } else if ext - v >= 0.055 {
                osc += 1;
                seek_high = false;
                ext = v;
            }
        } else if v < ext {
            ext = v;
        } else if v - ext >= 0.055 {
            osc += 1;
            seek_high = true;
            ext = v;
        }
    }
    osc >= min_oscillations
}

fn build_digit_templates(is_right: bool, parity: EanParity, kernel: &[f32]) -> [[f32; 7 * SUB]; 10] {
    let mut out = [[0.0f32; 7 * SUB]; 10];
    // Pad 2 modules on each side:
    // By EAN/UPC specification, every L/G digit has a guaranteed BAR (0.0) immediately to its left
    // and a guaranteed SPACE (1.0) immediately to its right; every R digit is the exact mirror!
    let pad = 2 * SUB;
    let left_adj = if is_right { 1.0f32 } else { 0.0f32 };
    let right_adj = if is_right { 0.0f32 } else { 1.0f32 };
    let mut raw = vec![0.5f32; 7 * SUB + 2 * pad];
    let mut blurred = vec![0.0f32; raw.len()];

    for d in 0..10u8 {
        raw.fill(0.5);
        for s in 0..SUB {
            raw[pad - SUB + s] = left_adj;
            raw[pad + 7 * SUB + s] = right_adj;
        }
        let mods = ideal_digit_modules(d, is_right, parity);
        for (m, &v) in mods.iter().enumerate() {
            for s in 0..SUB {
                raw[pad + m * SUB + s] = v;
            }
        }
        convolve_1d(&raw, kernel, &mut blurred);
        out[d as usize].copy_from_slice(&blurred[pad..pad + 7 * SUB]);
    }
    out
}

fn blur_binary_slice(mods: &[f32], left_pad: f32, right_pad: f32, kernel: &[f32]) -> Vec<f32> {
    let pad = 2 * SUB;
    let mut raw = vec![0.5f32; mods.len() * SUB + 2 * pad];
    for i in 0..pad {
        raw[i] = left_pad;
        raw[pad + mods.len() * SUB + i] = right_pad;
    }
    for (m, &v) in mods.iter().enumerate() {
        for s in 0..SUB {
            raw[pad + m * SUB + s] = v;
        }
    }
    let mut blurred = vec![0.0f32; raw.len()];
    convolve_1d(&raw, kernel, &mut blurred);
    blurred[pad..pad + mods.len() * SUB].to_vec()
}

#[inline]
fn sample_slot(sig: &[f32], start_pos: f32, mod_w: f32, dst: &mut [f32; 7 * SUB]) {
    let step = mod_w / (SUB as f32);
    for (i, v) in dst.iter_mut().enumerate() {
        *v = sample_1d_linear(sig, start_pos + (i as f32 + 0.5) * step);
    }
}

#[inline]
fn sample_patch(sig: &[f32], start_pos: f32, mod_w: f32, dst: &mut [f32]) {
    let step = mod_w / (SUB as f32);
    for (i, v) in dst.iter_mut().enumerate() {
        *v = sample_1d_linear(sig, start_pos + (i as f32 + 0.5) * step);
    }
}

#[inline]
fn mse(a: &[f32], b: &[f32]) -> f32 {
    let mut s = 0.0f32;
    for i in 0..a.len() {
        let d = a[i] - b[i];
        s += d * d;
    }
    s / a.len() as f32
}

#[inline]
fn neg_mse_score(a: &[f32], b: &[f32]) -> f32 {
    // Scaled negative MSE (proportional to Gaussian log-likelihood)
    -mse(a, b) / 0.08
}

#[inline]
fn pearson_corr(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    if n < 2 {
        return 0.0;
    }
    let nf = n as f32;
    let ma = a[..n].iter().sum::<f32>() / nf;
    let mb = b[..n].iter().sum::<f32>() / nf;
    let mut num = 0.0f32;
    let mut da = 0.0f32;
    let mut db = 0.0f32;
    for i in 0..n {
        let xa = a[i] - ma;
        let xb = b[i] - mb;
        num += xa * xb;
        da += xa * xa;
        db += xb * xb;
    }
    let denom = (da * db).sqrt();
    if denom < 1e-6 {
        0.0
    } else {
        (num / denom).clamp(-1.0, 1.0)
    }
}
