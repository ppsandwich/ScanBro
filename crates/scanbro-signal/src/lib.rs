//! Stage 3: Geometric Rectification & Robust 1D Reflectance Signal Extraction.
//!
//! Converts a 2D image region defined by an `Obb` into a clean, continuous `[0.0, 1.0]`
//! 1D reflectance waveform without premature hard binarization.

use scanbro_types::{ColorChannel, ImageView, Obb, Polarity};

/// Extracted 1D reflectance waveform and signal-quality telemetry from an `Obb`.
#[derive(Debug, Clone)]
pub struct ExtractedSignal {
    /// Raw stacked reflectance profile in `[0.0, 1.0]` (before local envelope normalization).
    pub raw: Vec<f32>,
    /// Envelope-normalized continuous reflectance profile in `[0.0, 1.0]` (`0.0 = bar`, `1.0 = space`).
    pub normalized: Vec<f32>,
    /// Individual aligned scanlines (`num_lines * sample_len`) retained for band half-code stitching.
    pub scanlines: Vec<f32>,
    pub num_lines: usize,
    pub sample_len: usize,
    /// Pixels per sample along the scanline axis (`obb.width / sample_len`).
    pub px_per_sample: f32,
    /// Fraction of pixels inside the OBB clipped by specular glare (`Y > 246`).
    pub glare_ratio: f32,
    /// Estimated optical blur sigma in samples (convert to pixels via `* px_per_sample`).
    pub blur_sigma_samples: f32,
    /// Estimated perspective height taper (`h_right / h_left`) if detectable.
    pub estimated_taper: f32,
    /// Cross-scanline correlation in `[0.0, 1.0]` measuring vertical bar uniformity
    /// (high on true 1D barcodes, very low on text lines & isotropic 2D clutter).
    pub scanline_consistency: f32,
    pub channel: ColorChannel,
    pub detected_polarity: Polarity,
}

/// Configuration for Stage 3 signal extraction.
#[derive(Debug, Clone, Copy)]
pub struct SignalConfig {
    pub num_scanlines: usize,
    pub min_samples: usize,
    pub max_samples: usize,
    pub oversample_factor: f32,
    /// Fraction of OBB height to sample (centered, avoids top/bottom HRI text).
    pub height_coverage: f32,
    /// Specular glare saturation threshold in `[0.0, 1.0]` (246/255 ≈ 0.965).
    pub glare_threshold: f32,
}

impl Default for SignalConfig {
    fn default() -> Self {
        Self {
            num_scanlines: 24,
            min_samples: 256,
            max_samples: 1024,
            oversample_factor: 2.0,
            height_coverage: 0.86,
            glare_threshold: 246.0 / 255.0,
        }
    }
}

/// Extract a robust, glare-masked, sub-pixel-aligned, envelope-normalized 1D waveform along `obb`.
pub fn extract_signal(
    image: &ImageView<'_>,
    obb: &Obb,
    channel: ColorChannel,
    config: &SignalConfig,
) -> Option<ExtractedSignal> {
    if !image.is_valid() || obb.width < 16.0 || obb.height < 1.0 {
        return None;
    }

    let num_lines = if image.height <= 2 || obb.height <= 2.0 {
        1
    } else {
        config
            .num_scanlines
            .min((obb.height.ceil() as usize).max(1))
            .max(1)
    };
    let sample_len = ((obb.width * config.oversample_factor).round() as usize)
        .clamp(config.min_samples, config.max_samples);
    let px_per_sample = obb.width / (sample_len as f32);

    // Optional PCA weights when ColorChannel::Pca is requested on an RGB image.
    let pca_weights = if channel == ColorChannel::Pca {
        compute_obb_rgb_pca(image, obb)
    } else {
        None
    };

    let (ux, uy) = obb.scan_axis();
    let (vx, vy) = obb.bar_axis();
    let half_w = obb.width * 0.5;
    let span_h = if num_lines == 1 {
        0.0
    } else {
        (obb.height * config.height_coverage).max(1.0)
    };

    // 1. Oriented multi-scanline bilinear sampling
    let mut lines = vec![0.0f32; num_lines * sample_len];
    let mut glare_count = 0usize;
    let mut total_samples = 0usize;

    for r in 0..num_lines {
        let frac_v = if num_lines > 1 {
            (r as f32) / ((num_lines - 1) as f32) - 0.5
        } else {
            0.0
        };
        let off_v = frac_v * span_h;
        let base_x = obb.cx + vx * off_v - ux * half_w;
        let base_y = obb.cy + vy * off_v - uy * half_w;
        let step_x = ux * (obb.width / (sample_len - 1) as f32);
        let step_y = uy * (obb.width / (sample_len - 1) as f32);

        let dst = &mut lines[r * sample_len..(r + 1) * sample_len];
        for i in 0..sample_len {
            let sx = base_x + step_x * (i as f32);
            let sy = base_y + step_y * (i as f32);
            let val = sample_bilinear(image, sx, sy, channel, pca_weights);
            dst[i] = val;
            if val >= config.glare_threshold {
                glare_count += 1;
            }
            total_samples += 1;
        }
    }

    let glare_ratio = if total_samples > 0 {
        glare_count as f32 / total_samples as f32
    } else {
        0.0
    };

    // 2. Pick cleanest reference scanline (high edge energy, low glare)
    let mut best_line = num_lines / 2;
    let mut best_score = -1.0f32;
    for r in 0..num_lines {
        let row = &lines[r * sample_len..(r + 1) * sample_len];
        let mut grad = 0.0f32;
        let mut glare = 0usize;
        for i in 1..sample_len {
            grad += (row[i] - row[i - 1]).abs();
            if row[i] >= config.glare_threshold {
                glare += 1;
            }
        }
        let non_glare = 1.0 - (glare as f32 / sample_len as f32);
        let score = grad * non_glare * non_glare;
        if score > best_score {
            best_score = score;
            best_line = r;
        }
    }

    // 3. Sub-pixel align each scanline to the reference scanline via cross-correlation
    let ref_row: Vec<f32> = lines[best_line * sample_len..(best_line + 1) * sample_len].to_vec();
    let max_lag = 8isize.min((sample_len / 24) as isize);
    let mut aligned = vec![0.0f32; num_lines * sample_len];

    for r in 0..num_lines {
        let src = &lines[r * sample_len..(r + 1) * sample_len];
        let dst = &mut aligned[r * sample_len..(r + 1) * sample_len];
        if r == best_line {
            dst.copy_from_slice(src);
        } else {
            let lag = estimate_subpixel_lag(&ref_row, src, max_lag, config.glare_threshold);
            shift_line_linear(src, dst, lag);
        }
    }

    // 4. Glare/scratch masking + Huber/trimmed-mean stacking across aligned scanlines
    let mut raw = vec![0.0f32; sample_len];
    let mut col_vals = Vec::with_capacity(num_lines);
    let mut col_clean = Vec::with_capacity(num_lines);

    for i in 0..sample_len {
        col_vals.clear();
        col_clean.clear();
        for r in 0..num_lines {
            let v = aligned[r * sample_len + i];
            col_vals.push(v);
            if v < config.glare_threshold {
                col_clean.push(v);
            }
        }
        // Prefer non-glare pixels whenever at least 3 clean scanlines exist at this column!
        let active = if col_clean.len() >= 3 {
            &mut col_clean
        } else {
            &mut col_vals
        };
        active.sort_by(|a, b| a.total_cmp(b));
        let n = active.len();
        // Trimmed mean (drop outer 20% on each side -> rejects dark scratches, stickers, & specular streaks)
        let trim = (n / 5).min((n - 1) / 2);
        let slice = &active[trim..n - trim];
        let sum: f32 = slice.iter().sum();
        raw[i] = sum / (slice.len() as f32);
    }

    // 5. Rolling local envelope normalization (strips diagonal shadows & lighting gradients)
    let mut normalized = normalize_rolling_envelope(&raw);

    // 6. Auto-detect polarity (white bars on black background -> invert)
    let detected_polarity = detect_polarity(&normalized);
    if detected_polarity == Polarity::Inverted {
        for v in &mut normalized {
            *v = 1.0 - *v;
        }
    }

    let blur_sigma_samples = estimate_blur_sigma(&normalized);
    let estimated_taper = estimate_vertical_taper(&aligned, num_lines, sample_len);
    let scanline_consistency = compute_scanline_consistency(&aligned, &raw, num_lines, sample_len);

    Some(ExtractedSignal {
        raw,
        normalized,
        scanlines: aligned,
        num_lines,
        sample_len,
        px_per_sample,
        glare_ratio,
        blur_sigma_samples,
        estimated_taper,
        scanline_consistency,
        channel,
        detected_polarity,
    })
}

/// Normalize a 1D reflectance profile into `[0.0, 1.0]` using a rolling local min/max envelope
/// sized to handle uneven lighting gradients and hard shadows without erasing wide bars.
pub fn normalize_rolling_envelope(raw: &[f32]) -> Vec<f32> {
    let n = raw.len();
    if n == 0 {
        return Vec::new();
    }
    // Window covers ~1/7 of the scanline (at least 3x wider than the widest 4-module bar)
    let half_win = (n / 12).clamp(16, 96);

    let mut local_min = vec![0.0f32; n];
    let mut local_max = vec![0.0f32; n];

    // O(n) monotonic deque sliding min and max
    let mut min_dq: std::collections::VecDeque<usize> = std::collections::VecDeque::with_capacity(half_win * 2 + 2);
    let mut max_dq: std::collections::VecDeque<usize> = std::collections::VecDeque::with_capacity(half_win * 2 + 2);

    // Preload initial [0..=half_win]
    let init_end = half_win.min(n - 1);
    for j in 0..=init_end {
        while let Some(&back) = min_dq.back() {
            if raw[back] >= raw[j] {
                min_dq.pop_back();
            } else {
                break;
            }
        }
        min_dq.push_back(j);
        while let Some(&back) = max_dq.back() {
            if raw[back] <= raw[j] {
                max_dq.pop_back();
            } else {
                break;
            }
        }
        max_dq.push_back(j);
    }

    for i in 0..n {
        let right = i + half_win;
        if right > init_end && right < n {
            while let Some(&back) = min_dq.back() {
                if raw[back] >= raw[right] {
                    min_dq.pop_back();
                } else {
                    break;
                }
            }
            min_dq.push_back(right);
            while let Some(&back) = max_dq.back() {
                if raw[back] <= raw[right] {
                    max_dq.pop_back();
                } else {
                    break;
                }
            }
            max_dq.push_back(right);
        }
        let left = i.saturating_sub(half_win);
        while let Some(&front) = min_dq.front() {
            if front < left {
                min_dq.pop_front();
            } else {
                break;
            }
        }
        while let Some(&front) = max_dq.front() {
            if front < left {
                max_dq.pop_front();
            } else {
                break;
            }
        }
        local_min[i] = raw[*min_dq.front().unwrap()];
        local_max[i] = raw[*max_dq.front().unwrap()];
    }

    // Smooth envelopes gently so quiet-zone flat regions don't amplify sensor noise
    let mut global_min = f32::INFINITY;
    let mut global_max = f32::NEG_INFINITY;
    for &v in raw {
        global_min = global_min.min(v);
        global_max = global_max.max(v);
    }
    let global_span = (global_max - global_min).max(0.05);
    let min_contrast = (global_span * 0.25).max(0.04);

    let smooth_r = (half_win / 3).max(4);
    let sm_min = box_smooth_1d(&local_min, smooth_r);
    let sm_max = box_smooth_1d(&local_max, smooth_r);

    let mut out = vec![0.0f32; n];
    for i in 0..n {
        let lo = sm_min[i];
        let hi = sm_max[i];
        let span = hi - lo;
        if span < min_contrast {
            // Flat region (quiet zone): map relative to global min/max so white stays ~1.0 and black stays ~0.0
            out[i] = ((raw[i] - global_min) / global_span).clamp(0.0, 1.0);
        } else {
            out[i] = ((raw[i] - lo) / span).clamp(0.0, 1.0);
        }
    }
    out
}

/// Detect whether quiet zones are dark (inverted white-on-black barcode) vs bright (normal).
pub fn detect_polarity(norm: &[f32]) -> Polarity {
    let n = norm.len();
    if n < 20 {
        return Polarity::Normal;
    }
    let edge_n = (n / 12).max(4);
    let left_mean: f32 = norm[..edge_n].iter().sum::<f32>() / edge_n as f32;
    let right_mean: f32 = norm[n - edge_n..].iter().sum::<f32>() / edge_n as f32;
    let qz_mean = 0.5 * (left_mean + right_mean);
    if qz_mean < 0.35 {
        Polarity::Inverted
    } else {
        Polarity::Normal
    }
}

/// Invert a `[0.0, 1.0]` normalized waveform (`1.0 - s[x]`).
pub fn invert_waveform(sig: &[f32]) -> Vec<f32> {
    sig.iter().map(|&v| 1.0 - v).collect()
}

/// Find the active barcode body span `[start, end]` (indices of first and last significant transitions)
/// so geometric rectifiers (projective & cylindrical) remap the barcode body cleanly while keeping quiet zones.
pub fn find_active_bar_span(sig: &[f32]) -> (usize, usize) {
    let n = sig.len();
    if n < 16 {
        return (0, n.saturating_sub(1));
    }
    // Locate first and last positions where reflectance drops below 0.55 (bar interior)
    let mut start = 0usize;
    for i in 1..(n - 1) {
        if sig[i] < 0.55 {
            start = i;
            break;
        }
    }
    let mut end = n - 1;
    for i in (1..(n - 1)).rev() {
        if sig[i] < 0.55 {
            end = i;
            break;
        }
    }
    if end <= start + 16 {
        (0, n - 1)
    } else {
        (start, end)
    }
}

/// 1D Projective Cross-Ratio Rectification across the active barcode span.
///
/// `ratio_r = h_right / h_left`:
/// - `ratio_r > 1.0`: right side is closer to camera (bars wider on right, compressed on left).
/// - `ratio_r < 1.0`: left side is closer to camera (bars wider on left, compressed on right).
/// Exact 1D Möbius projection: `x(t) = t / ((1 - t) * ratio_r + t)`.
pub fn rectify_projective(sig: &[f32], ratio_r: f32) -> Vec<f32> {
    let n = sig.len();
    if n < 16 || (ratio_r - 1.0).abs() < 1e-3 || ratio_r <= 0.1 {
        return sig.to_vec();
    }
    let (s, e) = find_active_bar_span(sig);
    let span = (e - s) as f32;
    let mut out = sig.to_vec();

    for i in s..=e {
        let t = (i - s) as f32 / span;
        let x_norm = t / ((1.0 - t) * ratio_r + t);
        let src_pos = (s as f32) + x_norm * span;
        out[i] = sample_1d_linear(sig, src_pos);
    }
    out
}

/// Cylindrical / Curved Surface Unwrapping across the active barcode span.
///
/// `phi_max_rad` is the half-wrap angle in `(0.05, 1.48)` radians (e.g., `1.0` rad = `115°` total wrap).
/// Uniform cylinder arc coordinate `u ∈ [-1, 1]` maps to projected image position
/// `x_norm(u) = sin(u * phi_max) / sin(phi_max)`.
pub fn unwrap_cylindrical(sig: &[f32], phi_max_rad: f32) -> Vec<f32> {
    let n = sig.len();
    let phi = phi_max_rad.clamp(0.05, 1.48);
    if n < 16 {
        return sig.to_vec();
    }
    let (s, e) = find_active_bar_span(sig);
    let span = (e - s) as f32;
    let center = 0.5 * (s + e) as f32;
    let half_span = 0.5 * span;
    let inv_sin_max = 1.0 / phi.sin();

    let mut out = sig.to_vec();
    for i in s..=e {
        let u = ((i as f32 - s as f32) / span) * 2.0 - 1.0; // [-1, 1]
        let x_norm = (u * phi).sin() * inv_sin_max; // [-1, 1]
        let src_pos = center + x_norm * half_span;
        out[i] = sample_1d_linear(sig, src_pos);
    }
    out
}

/// Extract `num_bands` vertical sub-band normalized waveforms (for spatial EAN/UPC half-code stitching
/// when a diagonal scratch or glare streak corrupts different halves on different vertical bands).
pub fn extract_vertical_bands(extracted: &ExtractedSignal, num_bands: usize) -> Vec<Vec<f32>> {
    let bands = num_bands.clamp(2, extracted.num_lines);
    let mut result = Vec::with_capacity(bands);
    let len = extracted.sample_len;

    for b in 0..bands {
        let r0 = (b * extracted.num_lines) / bands;
        let r1 = (((b + 1) * extracted.num_lines) / bands).max(r0 + 1).min(extracted.num_lines);
        let count = (r1 - r0) as f32;
        let mut raw_band = vec![0.0f32; len];
        for r in r0..r1 {
            let row = &extracted.scanlines[r * len..(r + 1) * len];
            for i in 0..len {
                raw_band[i] += row[i];
            }
        }
        for v in &mut raw_band {
            *v /= count;
        }
        let mut norm = normalize_rolling_envelope(&raw_band);
        if extracted.detected_polarity == Polarity::Inverted {
            for v in &mut norm {
                *v = 1.0 - *v;
            }
        }
        result.push(norm);
    }
    result
}

/// Estimate optical blur kernel width `sigma` (in samples) from the steepest edge rise-times.
/// For a Gaussian-blurred step edge, the max slope `|ds/dx|_max = 1 / (sqrt(2*PI) * sigma)`.
pub fn estimate_blur_sigma(norm: &[f32]) -> f32 {
    if norm.len() < 8 {
        return 0.5;
    }
    let mut slopes: Vec<f32> = Vec::with_capacity(norm.len());
    for i in 1..(norm.len() - 1) {
        let d = 0.5 * (norm[i + 1] - norm[i - 1]).abs();
        if d > 0.03 {
            slopes.push(d);
        }
    }
    if slopes.is_empty() {
        return 2.5;
    }
    slopes.sort_by(|a, b| a.total_cmp(b));
    // Use 92nd percentile slope (robust to single-pixel noise spikes)
    let idx = ((slopes.len() as f32) * 0.92) as usize;
    let peak_slope = slopes[idx.min(slopes.len() - 1)].max(0.02);
    let sigma = (1.0 / (2.506_628_3 * peak_slope)).clamp(0.3, 8.0);
    sigma
}

/// Estimate vertical bar-height taper (`h_right / h_left`) from the aligned scanline matrix
/// to detect oblique perspective tilt directly from geometry.
fn estimate_vertical_taper(aligned: &[f32], num_lines: usize, sample_len: usize) -> f32 {
    if num_lines < 6 || sample_len < 64 {
        return 1.0;
    }
    // Compare vertical extent of high-gradient rows in the left third vs right third
    let mut left_rows = 0usize;
    let mut right_rows = 0usize;
    let q1 = sample_len / 6;
    let q2 = sample_len / 2;
    let q3 = (sample_len * 5) / 6;

    for r in 0..num_lines {
        let row = &aligned[r * sample_len..(r + 1) * sample_len];
        let mut l_grad = 0.0f32;
        for i in (q1 + 1)..q2 {
            l_grad += (row[i] - row[i - 1]).abs();
        }
        let mut r_grad = 0.0f32;
        for i in (q2 + 1)..q3 {
            r_grad += (row[i] - row[i - 1]).abs();
        }
        let avg_l = l_grad / ((q2 - q1) as f32);
        let avg_r = r_grad / ((q3 - q2) as f32);
        if avg_l > 0.04 {
            left_rows += 1;
        }
        if avg_r > 0.04 {
            right_rows += 1;
        }
    }
    if left_rows >= 3 && right_rows >= 3 {
        (right_rows as f32 / left_rows as f32).clamp(0.45, 2.2)
    } else {
        1.0
    }
}

/// Measure vertical bar uniformity across aligned scanlines (75th-percentile Pearson correlation
/// between individual scanlines and the stacked composite profile).
/// True 1D barcodes score 0.60–0.99 even under scratches/glare/noise; prose text lines score < 0.30.
fn compute_scanline_consistency(
    aligned: &[f32],
    stacked: &[f32],
    num_lines: usize,
    sample_len: usize,
) -> f32 {
    if num_lines < 3 || sample_len < 16 {
        return 1.0;
    }
    let nf = sample_len as f32;
    let m_ref = stacked.iter().sum::<f32>() / nf;
    let mut var_ref = 0.0f32;
    for &v in stacked {
        let d = v - m_ref;
        var_ref += d * d;
    }
    if var_ref < 1e-5 {
        return 0.0;
    }

    let mut corrs = Vec::with_capacity(num_lines);
    for r in 0..num_lines {
        let row = &aligned[r * sample_len..(r + 1) * sample_len];
        let m_row = row.iter().sum::<f32>() / nf;
        let mut cov = 0.0f32;
        let mut var_row = 0.0f32;
        for i in 0..sample_len {
            let a = row[i] - m_row;
            let b = stacked[i] - m_ref;
            cov += a * b;
            var_row += a * a;
        }
        let denom = (var_row * var_ref).sqrt();
        let c = if denom > 1e-6 {
            (cov / denom).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        corrs.push(c);
    }
    corrs.sort_by(|a, b| a.total_cmp(b));
    // Median correlation across all scanlines: stays high even if 40% of rows have glare/scratches,
    // while random text lines have low correlation across every row!
    corrs[corrs.len() / 2].max(0.0)
}

/// Compute the dominant RGB PCA contrast axis on pixels inside `obb` via 3x3 covariance power iteration.
pub fn compute_obb_rgb_pca(image: &ImageView<'_>, obb: &Obb) -> Option<[f32; 3]> {
    image.rgb?;
    let (ux, uy) = obb.scan_axis();
    let (vx, vy) = obb.bar_axis();
    let steps_u = 32usize;
    let steps_v = 8usize;

    let mut samples = Vec::with_capacity(steps_u * steps_v);
    let mut mean = [0.0f32; 3];

    for rv in 0..steps_v {
        let fv = (rv as f32 / (steps_v - 1) as f32 - 0.5) * obb.height * 0.7;
        for ru in 0..steps_u {
            let fu = (ru as f32 / (steps_u - 1) as f32 - 0.5) * obb.width * 0.8;
            let x = (obb.cx + ux * fu + vx * fv).round() as i32;
            let y = (obb.cy + uy * fu + vy * fv).round() as i32;
            if x >= 0 && y >= 0 && (x as u32) < image.width && (y as u32) < image.height {
                if let Some([r, g, b]) = image.rgb_at(x as u32, y as u32) {
                    let v = [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
                    mean[0] += v[0];
                    mean[1] += v[1];
                    mean[2] += v[2];
                    samples.push(v);
                }
            }
        }
    }
    if samples.len() < 8 {
        return None;
    }
    let inv = 1.0 / samples.len() as f32;
    mean[0] *= inv;
    mean[1] *= inv;
    mean[2] *= inv;

    let mut cov = [[0.0f32; 3]; 3];
    for s in &samples {
        let d = [s[0] - mean[0], s[1] - mean[1], s[2] - mean[2]];
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }

    // Power iteration for dominant eigenvector
    let mut vec = [0.577f32, 0.577, 0.577];
    for _ in 0..12 {
        let nx = cov[0][0] * vec[0] + cov[0][1] * vec[1] + cov[0][2] * vec[2];
        let ny = cov[1][0] * vec[0] + cov[1][1] * vec[1] + cov[1][2] * vec[2];
        let nz = cov[2][0] * vec[0] + cov[2][1] * vec[1] + cov[2][2] * vec[2];
        let norm = (nx * nx + ny * ny + nz * nz).sqrt();
        if norm < 1e-8 {
            return None;
        }
        vec = [nx / norm, ny / norm, nz / norm];
    }

    // Ensure positive projection correlates with bright background
    if vec[0] + vec[1] + vec[2] < 0.0 {
        vec = [-vec[0], -vec[1], -vec[2]];
    }
    Some(vec)
}

#[inline]
fn sample_bilinear(
    image: &ImageView<'_>,
    x: f32,
    y: f32,
    channel: ColorChannel,
    pca: Option<[f32; 3]>,
) -> f32 {
    let max_x = (image.width - 1) as f32;
    let max_y = (image.height - 1) as f32;
    let cx = x.clamp(0.0, max_x);
    let cy = y.clamp(0.0, max_y);

    let x0 = cx.floor() as u32;
    let y0 = cy.floor() as u32;
    let x1 = (x0 + 1).min(image.width - 1);
    let y1 = (y0 + 1).min(image.height - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;

    let p00 = pixel_channel_val(image, x0, y0, channel, pca);
    let p10 = pixel_channel_val(image, x1, y0, channel, pca);
    let p01 = pixel_channel_val(image, x0, y1, channel, pca);
    let p11 = pixel_channel_val(image, x1, y1, channel, pca);

    let top = p00 + fx * (p10 - p00);
    let bot = p01 + fx * (p11 - p01);
    top + fy * (bot - top)
}

#[inline]
fn pixel_channel_val(
    image: &ImageView<'_>,
    x: u32,
    y: u32,
    channel: ColorChannel,
    pca: Option<[f32; 3]>,
) -> f32 {
    if channel == ColorChannel::Luma || image.rgb.is_none() {
        return image.luma_at(x, y) as f32 * (1.0 / 255.0);
    }
    let [r, g, b] = image.rgb_at(x, y).unwrap_or([0, 0, 0]);
    match channel {
        ColorChannel::Luma => image.luma_at(x, y) as f32 * (1.0 / 255.0),
        ColorChannel::Red => r as f32 * (1.0 / 255.0),
        ColorChannel::Green => g as f32 * (1.0 / 255.0),
        ColorChannel::Blue => b as f32 * (1.0 / 255.0),
        ColorChannel::Pca => {
            if let Some(w) = pca {
                ((r as f32 * w[0] + g as f32 * w[1] + b as f32 * w[2]) * (1.0 / 255.0))
                    .clamp(0.0, 1.0)
            } else {
                image.luma_at(x, y) as f32 * (1.0 / 255.0)
            }
        }
    }
}

/// Estimate sub-pixel shift `lag` such that `src[i + lag] ≈ ref_row[i]`.
pub fn estimate_subpixel_lag(
    ref_row: &[f32],
    src: &[f32],
    max_lag: isize,
    glare_thresh: f32,
) -> f32 {
    let n = ref_row.len();
    if n < 32 || max_lag <= 0 {
        return 0.0;
    }
    let margin = max_lag as usize + 2;
    if n <= 2 * margin + 8 {
        return 0.0;
    }

    let mut best_lag = 0isize;
    let mut best_err = f32::INFINITY;
    let num_lags = (2 * max_lag + 1) as usize;
    let mut errs = vec![f32::INFINITY; num_lags];

    for (idx, lag) in (-max_lag..=max_lag).enumerate() {
        let mut err = 0.0f32;
        let mut count = 0u32;
        for i in margin..(n - margin) {
            let a = ref_row[i];
            let b = src[(i as isize + lag) as usize];
            if a >= glare_thresh || b >= glare_thresh {
                continue;
            }
            let d = a - b;
            err += d * d;
            count += 1;
        }
        if count >= 16 {
            let mse = err / count as f32;
            errs[idx] = mse;
            if mse < best_err {
                best_err = mse;
                best_lag = lag;
            }
        }
    }

    // Parabolic sub-pixel refinement around best_lag
    let bi = (best_lag + max_lag) as usize;
    if bi > 0 && bi + 1 < num_lags {
        let y0 = errs[bi - 1];
        let y1 = errs[bi];
        let y2 = errs[bi + 1];
        let denom = y0 - 2.0 * y1 + y2;
        if denom.abs() > 1e-8 && y0.is_finite() && y2.is_finite() {
            let frac = 0.5 * (y0 - y2) / denom;
            return best_lag as f32 + frac.clamp(-0.5, 0.5);
        }
    }
    best_lag as f32
}

/// Shift `src` by floating-point `lag` (`dst[i] = src[i + lag]`) using linear interpolation.
pub fn shift_line_linear(src: &[f32], dst: &mut [f32], lag: f32) {
    let n = src.len();
    for i in 0..n {
        dst[i] = sample_1d_linear(src, i as f32 + lag);
    }
}

#[inline]
pub fn sample_1d_linear(sig: &[f32], pos: f32) -> f32 {
    let max_p = (sig.len() - 1) as f32;
    let p = pos.clamp(0.0, max_p);
    let i0 = p.floor() as usize;
    let i1 = (i0 + 1).min(sig.len() - 1);
    let f = p - i0 as f32;
    sig[i0] + f * (sig[i1] - sig[i0])
}

fn box_smooth_1d(src: &[f32], radius: usize) -> Vec<f32> {
    let n = src.len();
    if n == 0 || radius == 0 {
        return src.to_vec();
    }
    let mut prefix = vec![0.0f32; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + src[i];
    }
    let mut out = vec![0.0f32; n];
    for i in 0..n {
        let l = i.saturating_sub(radius);
        let r = (i + radius + 1).min(n);
        out[i] = (prefix[r] - prefix[l]) / ((r - l) as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_normalizer_removes_strong_illumination_gradient() {
        // Alternate black/white bars under a 4:1 left-to-right shadow gradient
        let n = 400;
        let mut raw = vec![0.0f32; n];
        for i in 0..n {
            let illum = 0.25 + 0.75 * (i as f32 / n as f32);
            let is_bar = (i >= 40 && i < 360) && ((i / 6) % 2 == 0);
            raw[i] = if is_bar { 0.1 * illum } else { 0.95 * illum };
        }
        let norm = normalize_rolling_envelope(&raw);
        // Bars (48: 48/6=8 even, 348: 348/6=58 even) and spaces (42: 42/6=7 odd, 342: 342/6=57 odd)
        assert!(norm[48] < 0.15, "Left bar normalized too high: {}", norm[48]);
        assert!(norm[42] > 0.80, "Left space normalized too low: {}", norm[42]);
        assert!(norm[348] < 0.15, "Right bar normalized too high: {}", norm[348]);
        assert!(norm[342] > 0.80, "Right space normalized too low: {}", norm[342]);
    }

    #[test]
    fn cylindrical_unwrap_restores_uniform_pitch() {
        // Create uniform bars warped onto a 60-degree half-angle cylinder, then unwrap
        let n = 500;
        let phi = 1.05f32; // ~120 deg total wrap
        let mut warped = vec![1.0f32; n];
        let s = 50usize;
        let e = 450usize;
        let center = 250.0f32;
        let half = 200.0f32;
        for i in s..=e {
            let x_norm = ((i as f32 - center) / half).clamp(-1.0, 1.0);
            let u = (x_norm * phi.sin()).asin() / phi; // surface coord in [-1, 1]
            let stripe = ((u + 1.0) * 10.0) as i32;
            warped[i] = if stripe % 2 == 0 { 0.0 } else { 1.0 };
        }
        let unwrapped = unwrap_cylindrical(&warped, phi);
        // Every stripe in unwrapped [50..450] should now be 20 samples wide!
        assert!(unwrapped[55] < 0.2);
        assert!(unwrapped[75] > 0.8);
        assert!(unwrapped[435] > 0.8);
    }
}
