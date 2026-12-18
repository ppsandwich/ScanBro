//! Stage 4: Adaptive Multi-Tier 1D Barcode Decoding Engine.
//!
//! Cascades cleanly from sub-2ms deterministic Tier 1 E2E decoding into progressively deeper
//! Tier 2 recovery stages (1D FFT Wiener & Richardson-Lucy deconvolution, projective/cylindrical
//! geometric unwrapping, blurred deformable-template Viterbi decoding, and spatial half-code
//! stitching).

pub mod deconv;
pub mod edges;
pub mod quality;
pub mod tier1_e2e;
pub mod tier2_soft;

use crate::deconv::{
    box_kernel, box_kernel_f32, deconvolve_rl_1d, deconvolve_wiener_1d, gaussian_kernel,
};
use crate::edges::extract_subpixel_runs;
use crate::tier1_e2e::{
    decode_runs_tier1, extract_ean13_halves, stitch_ean13_halves, DecoderOptions, Ean13Half,
    RawDecode,
};
use crate::tier2_soft::{decode_ean13_soft_viterbi, decode_ean8_soft_viterbi};
use scanbro_signal::{
    extract_vertical_bands, invert_waveform, rectify_projective, unwrap_cylindrical,
    ExtractedSignal,
};
use scanbro_types::{DecodeTier, Polarity};

/// Result of Stage 4 cascade on a waveform or extracted signal.
#[derive(Debug, Clone)]
pub struct Stage4Outcome {
    pub decode: RawDecode,
    pub tier: DecodeTier,
    pub polarity: Polarity,
}

/// Depth budget controlling how far Stage 4 escalates when Tier 1 fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CascadeDepth {
    /// Ultra-fast video frame pass (Tier 1 + light deconvolution + fast soft Viterbi).
    RealtimeFast,
    /// Full resilient video frame pass (adds projective/cylindrical unwrap + spatial half-stitch).
    RealtimeResilient,
    /// Unconstrained Photo/Gallery Rescue pass (full multi-PSF deconv + wide geometric sweep + soft Viterbi).
    PhotoRescue,
}

/// Decode a single normalized 1D reflectance waveform `[0.0, 1.0]` through the Stage 4 cascade.
pub fn decode_waveform(
    norm: &[f32],
    initial_polarity: Polarity,
    opts: &DecoderOptions,
    depth: CascadeDepth,
) -> Option<Stage4Outcome> {
    // 1. Tier 1 Fast Path (< 2 ms): sub-pixel E2E at standard and sensitive prominences
    for &prom in &[0.14f32, 0.085] {
        let runs = extract_subpixel_runs(norm, prom);
        if let Some(d) = decode_runs_tier1(&runs, opts) {
            return Some(Stage4Outcome {
                decode: d,
                tier: DecodeTier::Tier1E2e,
                polarity: initial_polarity,
            });
        }
    }

    // Also try opposite polarity in case quiet zone was clipped or darkly bordered
    let inv = invert_waveform(norm);
    let opposite_polarity = match initial_polarity {
        Polarity::Normal => Polarity::Inverted,
        Polarity::Inverted => Polarity::Normal,
    };
    let runs_inv = extract_subpixel_runs(&inv, 0.14);
    if let Some(d) = decode_runs_tier1(&runs_inv, opts) {
        return Some(Stage4Outcome {
            decode: d,
            tier: DecodeTier::Tier1E2e,
            polarity: opposite_polarity,
        });
    }

    // 2. Tier 2A: 1D Regularized Wiener & Richardson-Lucy Deconvolution (optical defocus & motion blur)
    let sigmas: &[f32] = match depth {
        CascadeDepth::RealtimeFast => &[1.8, 3.2],
        CascadeDepth::RealtimeResilient => &[1.4, 2.6, 4.2, 6.0],
        CascadeDepth::PhotoRescue => &[1.2, 2.2, 3.4, 4.8, 6.4, 7.6],
    };
    let rl_iters = if depth == CascadeDepth::PhotoRescue { 14 } else { 10 };
    for &sigma in sigmas {
        let k = gaussian_kernel(sigma);
        let wiener = deconvolve_wiener_1d(norm, &k, 0.015);
        for &prom in &[0.14f32, 0.09] {
            let runs = extract_subpixel_runs(&wiener, prom);
            if let Some(d) = decode_runs_tier1(&runs, opts) {
                return Some(Stage4Outcome {
                    decode: d,
                    tier: DecodeTier::Tier2Deconv,
                    polarity: initial_polarity,
                });
            }
        }
        let sharpened = deconvolve_rl_1d(norm, &k, rl_iters);
        for &prom in &[0.13f32, 0.085] {
            let runs = extract_subpixel_runs(&sharpened, prom);
            if let Some(d) = decode_runs_tier1(&runs, opts) {
                return Some(Stage4Outcome {
                    decode: d,
                    tier: DecodeTier::Tier2Deconv,
                    polarity: initial_polarity,
                });
            }
        }
    }

    // Motion-blur boxcar FFT Wiener deconvolution
    let box_lens: &[usize] = match depth {
        CascadeDepth::RealtimeFast => &[5, 9, 13],
        CascadeDepth::RealtimeResilient => &[5, 9, 13, 17, 21],
        CascadeDepth::PhotoRescue => &[5, 7, 9, 11, 13, 15, 17, 19, 21, 23, 25],
    };
    for &blen in box_lens {
        let k = box_kernel(blen);
        let wiener = deconvolve_wiener_1d(norm, &k, 0.012);
        for &prom in &[0.14f32, 0.09] {
            let runs = extract_subpixel_runs(&wiener, prom);
            if let Some(d) = decode_runs_tier1(&runs, opts) {
                return Some(Stage4Outcome {
                    decode: d,
                    tier: DecodeTier::Tier2Deconv,
                    polarity: initial_polarity,
                });
            }
        }
    }

    // 3. Tier 2B: Geometric Unwrapping (1D Projective Cross-Ratio & Cylindrical Inverse-Arcsine)
    if depth != CascadeDepth::RealtimeFast {
        let proj_ratios: &[f32] = match depth {
            CascadeDepth::PhotoRescue => &[0.45, 0.58, 0.72, 0.85, 1.18, 1.38, 1.72, 2.20],
            _ => &[0.55, 0.72, 1.38, 1.82],
        };
        for &r in proj_ratios {
            let rect = rectify_projective(norm, r);
            let runs = extract_subpixel_runs(&rect, 0.12);
            if let Some(d) = decode_runs_tier1(&runs, opts) {
                return Some(Stage4Outcome {
                    decode: d,
                    tier: DecodeTier::Tier2GeometricUnwrap,
                    polarity: initial_polarity,
                });
            }
        }

        let cyl_phis: &[f32] = match depth {
            CascadeDepth::PhotoRescue => &[0.45, 0.68, 0.88, 1.05, 1.22, 1.36],
            _ => &[0.65, 0.92, 1.18, 1.34],
        };
        for &phi in cyl_phis {
            let unwrapped = unwrap_cylindrical(norm, phi);
            let runs = extract_subpixel_runs(&unwrapped, 0.12);
            if let Some(d) = decode_runs_tier1(&runs, opts) {
                return Some(Stage4Outcome {
                    decode: d,
                    tier: DecodeTier::Tier2GeometricUnwrap,
                    polarity: initial_polarity,
                });
            }
        }
    }

    // 4. Tier 2C: Soft-Decision Blurred Deformable Template + Exact Viterbi (NO Binarization!)
    if opts.enable_ean_upc {
        if let Some(d) = decode_ean13_soft_viterbi(norm, opts.upca_as_12_digits) {
            return Some(Stage4Outcome {
                decode: d,
                tier: DecodeTier::Tier2SoftViterbi,
                polarity: initial_polarity,
            });
        }
        if let Some(d) = decode_ean8_soft_viterbi(norm) {
            return Some(Stage4Outcome {
                decode: d,
                tier: DecodeTier::Tier2SoftViterbi,
                polarity: initial_polarity,
            });
        }
        if depth == CascadeDepth::PhotoRescue {
            if let Some(d) = decode_ean13_soft_viterbi(&inv, opts.upca_as_12_digits) {
                return Some(Stage4Outcome {
                    decode: d,
                    tier: DecodeTier::Tier2SoftViterbi,
                    polarity: opposite_polarity,
                });
            }
        }
    }

    None
}

/// Full Stage 4 decode on an `ExtractedSignal`, including:
/// - Bar-height uniformity guardrail (`scanline_consistency >= 0.30`)
/// - Main stacked waveform cascade
/// - Linear-space 1D FFT Wiener Deconvolution & Soft Viterbi directly on `extracted.raw`
/// - Taper-guided projective rectification
/// - Individual vertical-band fallback & Spatial EAN-13/UPC-A Half-Code Stitching
pub fn decode_extracted_signal(
    extracted: &ExtractedSignal,
    opts: &DecoderOptions,
    depth: CascadeDepth,
) -> Option<Stage4Outcome> {
    if extracted.scanline_consistency < 0.30 {
        return None;
    }

    // 1. Primary stacked envelope-normalized waveform cascade
    if let Some(hit) = decode_waveform(&extracted.normalized, extracted.detected_polarity, opts, depth)
    {
        return Some(hit);
    }

    // 2. Linear-space 1D FFT Wiener Deconvolution & Soft Viterbi directly on `extracted.raw`
    // Preserves exact `y = k * x` PSF linearity (avoiding non-linear rolling envelope distortion).
    if depth != CascadeDepth::RealtimeFast {
        if let Some(linear_sig) = linear_scale_raw(&extracted.raw, extracted.detected_polarity) {
            let sigmas: &[f32] = match depth {
                CascadeDepth::PhotoRescue => &[2.0, 3.4, 5.0, 6.8],
                _ => &[2.2, 4.0, 6.0],
            };
            for &sigma in sigmas {
                let k = gaussian_kernel(sigma);
                let restored = deconvolve_wiener_1d(&linear_sig, &k, 0.004);
                for &prom in &[0.14f32, 0.085] {
                    let runs = extract_subpixel_runs(&restored, prom);
                    if let Some(d) = decode_runs_tier1(&runs, opts) {
                        return Some(Stage4Outcome {
                            decode: d,
                            tier: DecodeTier::Tier2Deconv,
                            polarity: extracted.detected_polarity,
                        });
                    }
                }
            }

            // Physical-pixel fractional boxcar Wiener sweep (exact inversion of 4–13px linear motion blur)
            let px_lens: &[f32] = match depth {
                CascadeDepth::PhotoRescue => &[4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0],
                _ => &[5.0, 7.0, 9.0, 11.0],
            };
            let inv_pps = 1.0 / extracted.px_per_sample.max(0.2);
            for &px_len in px_lens {
                let k = box_kernel_f32(px_len * inv_pps);
                let restored = deconvolve_wiener_1d(&linear_sig, &k, 0.004);
                for &prom in &[0.14f32, 0.085] {
                    let runs = extract_subpixel_runs(&restored, prom);
                    if let Some(d) = decode_runs_tier1(&runs, opts) {
                        return Some(Stage4Outcome {
                            decode: d,
                            tier: DecodeTier::Tier2Deconv,
                            polarity: extracted.detected_polarity,
                        });
                    }
                }
            }

            // Linear-space Soft-Decision Viterbi (no rolling-envelope blur distortion!)
            if opts.enable_ean_upc {
                if let Some(d) = decode_ean13_soft_viterbi(&linear_sig, opts.upca_as_12_digits) {
                    return Some(Stage4Outcome {
                        decode: d,
                        tier: DecodeTier::Tier2SoftViterbi,
                        polarity: extracted.detected_polarity,
                    });
                }
                if let Some(d) = decode_ean8_soft_viterbi(&linear_sig) {
                    return Some(Stage4Outcome {
                        decode: d,
                        tier: DecodeTier::Tier2SoftViterbi,
                        polarity: extracted.detected_polarity,
                    });
                }
            }
        }
    }

    // 3. Taper-guided projective rectification
    if (extracted.estimated_taper - 1.0).abs() > 0.12 {
        let rect = rectify_projective(&extracted.normalized, extracted.estimated_taper);
        let runs = extract_subpixel_runs(&rect, 0.12);
        if let Some(d) = decode_runs_tier1(&runs, opts) {
            return Some(Stage4Outcome {
                decode: d,
                tier: DecodeTier::Tier2GeometricUnwrap,
                polarity: extracted.detected_polarity,
            });
        }
    }

    // 4. Individual Thin-Slice Scanlines & Spatial Half-Code Stitching
    // Crucial for real-world photos with:
    // (a) Perspective keystoning / shear (where vertical stacking smears tilted outer bars), and
    // (b) Large circular specular glare blobs covering 70% of bar height while a thin band stays clear!
    if extracted.num_lines >= 4 {
        let len = extracted.sample_len;
        let num_slices = extracted.num_lines.min(12);
        let mut all_halves: Vec<Ean13Half> = Vec::new();
        let mut best_slice_norm: Option<(Vec<f32>, f32)> = None;

        let mut slice_hits: Vec<RawDecode> = Vec::new();

        for s in 0..num_slices {
            let r = (s * (extracted.num_lines - 1)) / (num_slices - 1).max(1);
            // Average just 2 adjacent rows (zero keystone smear, gentle noise reduction)
            let r_next = (r + 1).min(extracted.num_lines - 1);
            let mut thin_raw = vec![0.0f32; len];
            let mut grad_energy = 0.0f32;
            let row_a = &extracted.scanlines[r * len..(r + 1) * len];
            let row_b = &extracted.scanlines[r_next * len..(r_next + 1) * len];
            for i in 0..len {
                thin_raw[i] = 0.5 * (row_a[i] + row_b[i]);
                if i > 0 {
                    grad_energy += (thin_raw[i] - thin_raw[i - 1]).abs();
                }
            }
            let mut thin_norm = scanbro_signal::normalize_rolling_envelope(&thin_raw);
            if extracted.detected_polarity == Polarity::Inverted {
                for v in &mut thin_norm {
                    *v = 1.0 - *v;
                }
            }

            // Ultra-fast Tier 1 E2E on each thin slice — collect consensus across slices
            for &prom in &[0.14f32, 0.085] {
                let runs = extract_subpixel_runs(&thin_norm, prom);
                if let Some(d) = decode_runs_tier1(&runs, opts) {
                    slice_hits.push(d);
                    break;
                }
                if opts.enable_ean_upc && prom > 0.10 {
                    all_halves.extend(extract_ean13_halves(&runs));
                }
            }

            if best_slice_norm.as_ref().is_none_or(|(_, g)| grad_energy > *g) {
                best_slice_norm = Some((thin_norm, grad_energy));
            }
        }

        // Also scan 5 vertical bands to gather consensus & halves
        if depth != CascadeDepth::RealtimeFast && extracted.num_lines >= 8 {
            for band in &extract_vertical_bands(extracted, 5) {
                let runs = extract_subpixel_runs(band, 0.12);
                if let Some(d) = decode_runs_tier1(&runs, opts) {
                    slice_hits.push(d);
                } else if opts.enable_ean_upc {
                    all_halves.extend(extract_ean13_halves(&runs));
                }
            }
        }

        // Pick the payload with highest multi-slice agreement (eliminates single-slice noise flukes)
        if !slice_hits.is_empty() {
            let mut best_group: Option<(usize, RawDecode)> = None;
            for cand in &slice_hits {
                let count = slice_hits
                    .iter()
                    .filter(|h| h.symbology == cand.symbology && h.payload == cand.payload)
                    .count();
                let replace = match &best_group {
                    None => true,
                    Some((best_c, best_d)) => {
                        count > *best_c
                            || (count == *best_c && cand.confidence > best_d.confidence)
                    }
                };
                if replace {
                    best_group = Some((count, cand.clone()));
                }
            }

            if let Some((agree_count, mut chosen)) = best_group {
                if agree_count >= 2 {
                    return Some(Stage4Outcome {
                        decode: chosen,
                        tier: DecodeTier::Tier1E2e,
                        polarity: extracted.detected_polarity,
                    });
                } else if depth == CascadeDepth::PhotoRescue {
                    return Some(Stage4Outcome {
                        decode: chosen,
                        tier: DecodeTier::Tier1E2e,
                        polarity: extracted.detected_polarity,
                    });
                } else if chosen.confidence >= 0.70 {
                    // Single-slice live video hit: cap confidence so Stage 5 requires multi-frame confirmation!
                    chosen.confidence = chosen.confidence.min(0.74);
                    return Some(Stage4Outcome {
                        decode: chosen,
                        tier: DecodeTier::Tier2HalfStitch,
                        polarity: extracted.detected_polarity,
                    });
                }
            }
        }

        // Spatial half-code stitch across all thin slices & 5 vertical bands
        if depth != CascadeDepth::RealtimeFast && opts.enable_ean_upc {
            if all_halves.len() >= 2 {
                if let Some(stitched) = stitch_ean13_halves(&all_halves, opts.upca_as_12_digits) {
                    return Some(Stage4Outcome {
                        decode: stitched,
                        tier: DecodeTier::Tier2HalfStitch,
                        polarity: extracted.detected_polarity,
                    });
                }
            }

            // In PhotoRescue / Resilient mode, run full Tier 2 (Deconv + Projective/Cyl + Soft)
            // on the sharpest un-smeared thin slice (escapes keystoned blur & giant glare blobs!)
            if let Some((sharp_slice, _)) = best_slice_norm {
                if let Some(hit) = decode_waveform(&sharp_slice, extracted.detected_polarity, opts, depth) {
                    return Some(hit);
                }
            }
        }
    }

    None
}

fn linear_scale_raw(raw: &[f32], polarity: Polarity) -> Option<Vec<f32>> {
    if raw.len() < 32 {
        return None;
    }
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for &v in raw {
        if v < lo {
            lo = v;
        }
        if v > hi {
            hi = v;
        }
    }
    let span = hi - lo;
    if span < 0.08 {
        return None;
    }
    let inv = 1.0 / span;
    let out: Vec<f32> = raw
        .iter()
        .map(|&v| {
            let s = ((v - lo) * inv).clamp(0.0, 1.0);
            if polarity == Polarity::Inverted {
                1.0 - s
            } else {
                s
            }
        })
        .collect();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scanbro_symbologies::encode_symbology;
    use scanbro_types::Symbology;

    fn render_1d(bits: &[u8], px_per_mod: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(bits.len() * px_per_mod);
        for &b in bits {
            let val = if b == 1 { 0.0 } else { 1.0 };
            out.extend(core::iter::repeat_n(val, px_per_mod));
        }
        out
    }

    #[test]
    fn tier1_decodes_all_priority_1d_symbologies_clean_and_reversed() {
        let cases = [
            (Symbology::Ean13, "4006381333931"),
            (Symbology::UpcA, "036000291452"),
            (Symbology::Ean8, "96385074"),
            (Symbology::UpcE, "04252614"),
            (Symbology::Code128, "SCANBRO-2026"),
            (Symbology::Gs1128, "01095011015300031727123110LOT42"),
            (Symbology::Code39, "ASSET-9042"),
            (Symbology::Code93, "CODE93-TEST"),
            (Symbology::Itf14, "00012345600012"),
            (Symbology::Codabar, "A12345-67B"),
        ];
        let opts = DecoderOptions::default();

        for (sym, payload) in cases {
            let bits = encode_symbology(sym, payload).unwrap();
            let sig = render_1d(&bits, 4);
            let res = decode_waveform(&sig, Polarity::Normal, &opts, CascadeDepth::RealtimeFast)
                .unwrap_or_else(|| panic!("Failed forward decode for {sym:?} {payload}"));
            assert_eq!(res.decode.symbology, sym);
            assert_eq!(res.decode.payload, payload);
            assert_eq!(res.tier, DecodeTier::Tier1E2e);

            // Also verify 180-degree reversed scanline!
            let rev: Vec<f32> = sig.iter().rev().copied().collect();
            let res_rev =
                decode_waveform(&rev, Polarity::Normal, &opts, CascadeDepth::RealtimeFast)
                    .unwrap_or_else(|| panic!("Failed reversed decode for {sym:?} {payload}"));
            assert_eq!(res_rev.decode.symbology, sym);
            assert_eq!(res_rev.decode.payload, payload);
        }
    }

    #[test]
    fn tier1_e2e_survives_heavy_ink_spread() {
        let bits = encode_symbology(Symbology::Code128, "INK-SPREAD-99").unwrap();
        let mut sig = render_1d(&bits, 6);
        let orig = sig.clone();
        for i in 1..(sig.len() - 1) {
            if orig[i - 1] < 0.5 || orig[i + 1] < 0.5 {
                sig[i] = 0.0;
            }
        }
        let res = decode_waveform(
            &sig,
            Polarity::Normal,
            &DecoderOptions::default(),
            CascadeDepth::RealtimeFast,
        )
        .expect("E2E must survive 33% ink spread");
        assert_eq!(res.decode.payload, "INK-SPREAD-99");
    }

    #[test]
    fn tier2_recovers_heavily_blurred_ean13() {
        let bits = encode_symbology(Symbology::Ean13, "5901234123457").unwrap();
        let clean = render_1d(&bits, 4);
        let k = gaussian_kernel(3.4);
        let mut blurred = vec![0.0f32; clean.len()];
        crate::deconv::convolve_1d(&clean, &k, &mut blurred);

        let res = decode_waveform(
            &blurred,
            Polarity::Normal,
            &DecoderOptions::default(),
            CascadeDepth::RealtimeResilient,
        )
        .expect("Tier 2 should recover heavily blurred EAN-13");
        assert_eq!(res.decode.payload, "5901234123457");
        assert_eq!(res.decode.symbology, Symbology::Ean13);
    }

    #[test]
    fn tier2_soft_viterbi_directly_decodes_severe_blur_without_binarization() {
        let bits = encode_symbology(Symbology::Ean13, "4006381333931").unwrap();
        let clean = render_1d(&bits, 4);
        let k = gaussian_kernel(4.2); // 1.05 modules blur — narrow spaces completely submerged!
        let mut blurred = vec![0.0f32; clean.len()];
        crate::deconv::convolve_1d(&clean, &k, &mut blurred);

        let res = decode_ean13_soft_viterbi(&blurred, true)
            .expect("Soft Viterbi must decode extreme blur directly");
        assert_eq!(res.payload, "4006381333931");
    }
}
