//! Stage 2A: Ultra-Fast 360° Structure Tensor & Gradient Anisotropy 1D Barcode Localizer.
//!
//! Operates directly on downscaled luminance (or optional max-contrast RGB gradients) using
//! pre-allocated scratch buffers so the real-time hot loop performs zero per-frame allocations.

use scanbro_types::{angle_diff_mod_pi, normalize_angle_mod_pi, ImageView, Obb};

/// Configuration for the Structure Tensor localizer.
#[derive(Debug, Clone, Copy)]
pub struct LocatorConfig {
    /// Target working width after power-of-two/integer downscaling (default: 400 px).
    pub target_work_width: u32,
    /// Tile size in downscaled pixels (default: 4 px).
    pub tile_size: usize,
    /// Minimum directional coherence `C = ((l1-l2)/(l1+l2))^2` in `[0, 1]` (default: 0.32).
    pub min_coherence: f32,
    /// Maximum orientation difference (radians) between adjacent tiles in a component (~25°).
    pub max_angle_diff_rad: f32,
    /// Maximum number of candidate OBBs returned per frame, sorted by score descending.
    pub max_candidates: usize,
    /// Quiet-zone expansion factor along the scanline axis (default: 0.30 = 15% each side).
    pub scanline_margin_ratio: f32,
}

impl Default for LocatorConfig {
    fn default() -> Self {
        Self {
            target_work_width: 420,
            tile_size: 4,
            min_coherence: 0.30,
            max_angle_diff_rad: 0.44, // ~25 degrees
            max_candidates: 8,
            scanline_margin_ratio: 0.32,
        }
    }
}

/// Reusable scratch memory to avoid per-frame heap allocations in the real-time pipeline.
#[derive(Default)]
pub struct LocatorScratch {
    small: Vec<f32>,
    jxx: Vec<f32>,
    jxy: Vec<f32>,
    jyy: Vec<f32>,
    s_jxx: Vec<f32>,
    s_jxy: Vec<f32>,
    s_jyy: Vec<f32>,
    coherence: Vec<f32>,
    energy: Vec<f32>,
    angle: Vec<f32>,
    active: Vec<u8>,
    dilated: Vec<u8>,
    visited: Vec<u8>,
    queue: Vec<usize>,
    comp_tiles: Vec<usize>,
}

/// Locate candidate 1D barcode Oriented Bounding Boxes (OBBs) across 0°–360°.
pub fn locate_barcodes(
    image: &ImageView<'_>,
    config: &LocatorConfig,
    scratch: &mut LocatorScratch,
) -> Vec<Obb> {
    if !image.is_valid() || image.width < 32 || image.height < 16 {
        return Vec::new();
    }

    let mut obbs = locate_on_channel(image, ChannelSource::Luma, config, scratch);

    // If RGB is available and luma found no strong candidates (e.g., red bars on white),
    // also search the maximum chromatic gradient plane.
    if image.rgb.is_some() && (obbs.is_empty() || obbs[0].coherence < 0.55) {
        let mut chroma_obbs = locate_on_channel(image, ChannelSource::MaxRgbGrad, config, scratch);
        for c in chroma_obbs.drain(..) {
            if !obbs.iter().any(|e| obbs_overlap_similar(e, &c)) {
                obbs.push(c);
            }
        }
        obbs.sort_by(|a, b| obb_rank_score(b).total_cmp(&obb_rank_score(a)));
        obbs.truncate(config.max_candidates);
    }

    obbs
}

/// Multi-scale localization for Photo/Gallery Rescue mode (searches at native/medium/coarse scales).
pub fn locate_barcodes_multiscale(
    image: &ImageView<'_>,
    scratch: &mut LocatorScratch,
) -> Vec<Obb> {
    let scales = [
        LocatorConfig {
            target_work_width: 420,
            min_coherence: 0.28,
            ..LocatorConfig::default()
        },
        LocatorConfig {
            target_work_width: 680,
            min_coherence: 0.25,
            ..LocatorConfig::default()
        },
        LocatorConfig {
            target_work_width: 260,
            min_coherence: 0.22,
            ..LocatorConfig::default()
        },
    ];

    let mut all = Vec::new();
    for cfg in &scales {
        let found = locate_barcodes(image, cfg, scratch);
        for obb in found {
            if !all.iter().any(|existing| obbs_overlap_similar(existing, &obb)) {
                all.push(obb);
            }
        }
    }
    all.sort_by(|a, b| obb_rank_score(b).total_cmp(&obb_rank_score(a)));
    all.truncate(12);
    all
}

#[derive(Clone, Copy)]
enum ChannelSource {
    Luma,
    MaxRgbGrad,
}

fn locate_on_channel(
    image: &ImageView<'_>,
    source: ChannelSource,
    config: &LocatorConfig,
    scratch: &mut LocatorScratch,
) -> Vec<Obb> {
    let scale = ((image.width as f32 / config.target_work_width as f32).round() as usize).max(1);
    let sw = (image.width as usize) / scale;
    let sh = (image.height as usize) / scale;
    if sw < 24 || sh < 16 {
        return Vec::new();
    }

    // 1. Box-downscale into scratch.small
    scratch.small.resize(sw * sh, 0.0);
    let inv_area = 1.0 / ((scale * scale) as f32 * 255.0);

    match source {
        ChannelSource::Luma => {
            if scale == 1 {
                for y in 0..sh {
                    let row = &image.luma[y * image.luma_stride..y * image.luma_stride + sw];
                    let dst = &mut scratch.small[y * sw..(y + 1) * sw];
                    for x in 0..sw {
                        dst[x] = row[x] as f32 * (1.0 / 255.0);
                    }
                }
            } else {
                for y in 0..sh {
                    let y0 = y * scale;
                    for x in 0..sw {
                        let x0 = x * scale;
                        let mut sum = 0u32;
                        for dy in 0..scale {
                            let row = &image.luma[(y0 + dy) * image.luma_stride..];
                            for dx in 0..scale {
                                sum += row[x0 + dx] as u32;
                            }
                        }
                        scratch.small[y * sw + x] = sum as f32 * inv_area;
                    }
                }
            }
        }
        ChannelSource::MaxRgbGrad => {
            let Some(rgb) = image.rgb else {
                return Vec::new();
            };
            // Project onto the minimum of (R, G, B) — dark bars of ANY ink colour (red, blue, green)
            // appear dark in at least one RGB channel!
            for y in 0..sh {
                let y0 = y * scale;
                for x in 0..sw {
                    let x0 = x * scale;
                    let mut sum = 0u32;
                    for dy in 0..scale {
                        let row = &rgb[(y0 + dy) * image.rgb_stride..];
                        for dx in 0..scale {
                            let idx = (x0 + dx) * 3;
                            let r = row[idx];
                            let g = row[idx + 1];
                            let b = row[idx + 2];
                            sum += r.min(g).min(b) as u32;
                        }
                    }
                    scratch.small[y * sw + x] = sum as f32 * inv_area;
                }
            }
        }
    }

    // 2. Compute Sobel gradients & accumulate 2x2 Structure Tensor J per tile
    let ts = config.tile_size.max(2);
    let tw = sw / ts;
    let th = sh / ts;
    if tw < 4 || th < 3 {
        return Vec::new();
    }
    let tlen = tw * th;

    scratch.jxx.clear();
    scratch.jxx.resize(tlen, 0.0);
    scratch.jxy.clear();
    scratch.jxy.resize(tlen, 0.0);
    scratch.jyy.clear();
    scratch.jyy.resize(tlen, 0.0);

    let small = &scratch.small;
    for y in 1..(sh - 1) {
        let ty = y / ts;
        if ty >= th {
            continue;
        }
        let r_up = (y - 1) * sw;
        let r_mid = y * sw;
        let r_dn = (y + 1) * sw;
        let t_row = ty * tw;
        for x in 1..(sw - 1) {
            let tx = x / ts;
            if tx >= tw {
                continue;
            }
            let ix = -small[r_up + x - 1] + small[r_up + x + 1]
                - 2.0 * small[r_mid + x - 1]
                + 2.0 * small[r_mid + x + 1]
                - small[r_dn + x - 1]
                + small[r_dn + x + 1];
            let iy = -small[r_up + x - 1] - 2.0 * small[r_up + x] - small[r_up + x + 1]
                + small[r_dn + x - 1]
                + 2.0 * small[r_dn + x]
                + small[r_dn + x + 1];

            let tidx = t_row + tx;
            scratch.jxx[tidx] += ix * ix;
            scratch.jxy[tidx] += ix * iy;
            scratch.jyy[tidx] += iy * iy;
        }
    }

    // 3. Smooth Structure Tensor over a 5x5 tile neighborhood (separable 5-tap box filter)
    // This pools gradients across ~20x20 downscaled pixels (multiple adjacent barcode bars).
    box_smooth_5x5(&scratch.jxx, &mut scratch.s_jxx, tw, th);
    box_smooth_5x5(&scratch.jxy, &mut scratch.s_jxy, tw, th);
    box_smooth_5x5(&scratch.jyy, &mut scratch.s_jyy, tw, th);

    // 4. Compute anisotropy coherence C, dominant gradient angle theta, and energy per tile
    scratch.coherence.resize(tlen, 0.0);
    scratch.energy.resize(tlen, 0.0);
    scratch.angle.resize(tlen, 0.0);

    let mut max_energy = 0.0f32;
    let mut sum_energy = 0.0f32;
    let eps = 1e-6f32;

    for i in 0..tlen {
        let jxx = scratch.s_jxx[i];
        let jxy = scratch.s_jxy[i];
        let jyy = scratch.s_jyy[i];
        let trace = jxx + jyy;
        let diff = jxx - jyy;
        let disc = (diff * diff + 4.0 * jxy * jxy).sqrt();
        let coh = if trace > eps {
            let ratio = disc / (trace + eps);
            (ratio * ratio).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let theta = normalize_angle_mod_pi(0.5 * (2.0 * jxy).atan2(diff));

        scratch.coherence[i] = coh;
        scratch.energy[i] = trace;
        scratch.angle[i] = theta;
        if trace > max_energy {
            max_energy = trace;
        }
        sum_energy += trace;
    }

    if max_energy < 1e-3 {
        return Vec::new();
    }

    // Adaptive energy threshold: resilient to low-contrast / blurred images while rejecting flat noise.
    let mean_energy = sum_energy / (tlen as f32);
    let energy_thresh = (max_energy * 0.06).max(mean_energy * 0.45).max(0.08);

    scratch.active.clear();
    scratch.active.resize(tlen, 0);
    for i in 0..tlen {
        if scratch.coherence[i] >= config.min_coherence && scratch.energy[i] >= energy_thresh {
            scratch.active[i] = 1;
        }
    }

    // 5. Directional morphological closing along each active tile's local orientation
    // Bridges 1-2 tile gaps caused by specular glare streaks or diagonal scratches!
    scratch.dilated.clear();
    scratch.dilated.extend_from_slice(&scratch.active);
    for ty in 1..(th - 1) {
        for tx in 1..(tw - 1) {
            let idx = ty * tw + tx;
            if scratch.active[idx] == 1 {
                continue;
            }
            // If opposite neighbors along horizontal, vertical, or diagonals are both active
            // with compatible orientations, bridge the gap.
            const PAIRS: [(isize, isize); 4] = [(1, 0), (0, 1), (1, 1), (1, -1)];
            for (dx, dy) in PAIRS {
                let a = ((ty as isize - dy) as usize) * tw + ((tx as isize - dx) as usize);
                let b = ((ty as isize + dy) as usize) * tw + ((tx as isize + dx) as usize);
                if scratch.active[a] == 1
                    && scratch.active[b] == 1
                    && angle_diff_mod_pi(scratch.angle[a], scratch.angle[b])
                        <= config.max_angle_diff_rad
                {
                    scratch.dilated[idx] = 1;
                    // Interpolate angle via double-angle vector sum
                    let s = (2.0 * scratch.angle[a]).sin() + (2.0 * scratch.angle[b]).sin();
                    let c = (2.0 * scratch.angle[a]).cos() + (2.0 * scratch.angle[b]).cos();
                    scratch.angle[idx] = normalize_angle_mod_pi(0.5 * s.atan2(c));
                    scratch.coherence[idx] = 0.5 * (scratch.coherence[a] + scratch.coherence[b]);
                    scratch.energy[idx] = 0.5 * (scratch.energy[a] + scratch.energy[b]);
                    break;
                }
            }
        }
    }

    // 6. Orientation-compatible 8-connected components -> tight Oriented Bounding Boxes
    scratch.visited.clear();
    scratch.visited.resize(tlen, 0);
    let mut obbs = Vec::new();
    let full_tile = (ts * scale) as f32;

    for start in 0..tlen {
        if scratch.dilated[start] == 0 || scratch.visited[start] != 0 {
            continue;
        }
        scratch.queue.clear();
        scratch.comp_tiles.clear();
        scratch.visited[start] = 1;
        scratch.queue.push(start);

        let mut head = 0;
        while head < scratch.queue.len() {
            let cur = scratch.queue[head];
            head += 1;
            scratch.comp_tiles.push(cur);

            let cx = (cur % tw) as isize;
            let cy = (cur / tw) as isize;
            let cur_ang = scratch.angle[cur];

            for dy in -1..=1 {
                let ny = cy + dy;
                if ny < 0 || ny >= th as isize {
                    continue;
                }
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = cx + dx;
                    if nx < 0 || nx >= tw as isize {
                        continue;
                    }
                    let nidx = (ny as usize) * tw + (nx as usize);
                    if scratch.dilated[nidx] == 1
                        && scratch.visited[nidx] == 0
                        && angle_diff_mod_pi(cur_ang, scratch.angle[nidx])
                            <= config.max_angle_diff_rad
                    {
                        scratch.visited[nidx] = 1;
                        scratch.queue.push(nidx);
                    }
                }
            }
        }

        // Minimum component area filter (rejects tiny noise speckles)
        if scratch.comp_tiles.len() < 8 {
            continue;
        }

        // Compute energy-weighted circular mean orientation (mod PI)
        let mut sin2 = 0.0f32;
        let mut cos2 = 0.0f32;
        let mut w_sum = 0.0f32;
        let mut coh_sum = 0.0f32;
        let mut eng_sum = 0.0f32;

        for &idx in &scratch.comp_tiles {
            let w = scratch.energy[idx] * scratch.coherence[idx];
            let a = scratch.angle[idx];
            sin2 += w * (2.0 * a).sin();
            cos2 += w * (2.0 * a).cos();
            w_sum += w;
            coh_sum += scratch.coherence[idx];
            eng_sum += scratch.energy[idx];
        }
        if w_sum <= eps {
            continue;
        }

        let mean_theta = normalize_angle_mod_pi(0.5 * sin2.atan2(cos2));
        let mean_coh = coh_sum / scratch.comp_tiles.len() as f32;
        let mean_eng = eng_sum / scratch.comp_tiles.len() as f32;

        // Project tile centers onto scan axis u = (cos, sin) and bar axis v = (-sin, cos)
        let (ux, uy) = (mean_theta.cos(), mean_theta.sin());
        let (vx, vy) = (-mean_theta.sin(), mean_theta.cos());

        let mut u_min = f32::INFINITY;
        let mut u_max = f32::NEG_INFINITY;
        let mut v_min = f32::INFINITY;
        let mut v_max = f32::NEG_INFINITY;

        for &idx in &scratch.comp_tiles {
            let px = ((idx % tw) as f32 + 0.5) * full_tile;
            let py = ((idx / tw) as f32 + 0.5) * full_tile;
            let u = px * ux + py * uy;
            let v = px * vx + py * vy;
            if u < u_min {
                u_min = u;
            }
            if u > u_max {
                u_max = u;
            }
            if v < v_min {
                v_min = v;
            }
            if v > v_max {
                v_max = v;
            }
        }

        let raw_w = (u_max - u_min) + full_tile;
        let raw_h = (v_max - v_min) + full_tile;

        // Reject degenerate shapes (must have enough width for bars and enough height)
        if raw_w < 36.0 || raw_h < 12.0 {
            continue;
        }

        // Expand along scanline axis to capture full quiet zones & outer guards
        let margin_u = (raw_w * config.scanline_margin_ratio).max(24.0);
        let width = raw_w + margin_u;
        let height = raw_h;

        let u_mid = 0.5 * (u_min + u_max);
        let v_mid = 0.5 * (v_min + v_max);
        let cx = u_mid * ux + v_mid * vx;
        let cy = u_mid * uy + v_mid * vy;

        obbs.push(Obb {
            cx,
            cy,
            width,
            height,
            angle: mean_theta,
            coherence: mean_coh,
            gradient_energy: mean_eng,
        });
    }

    // Merge nearby collinear fragments (e.g., barcode split by a thick glare streak or crease)
    merge_collinear_obbs(&mut obbs, config.max_angle_diff_rad);

    // Sort by quality score descending
    obbs.sort_by(|a, b| obb_rank_score(b).total_cmp(&obb_rank_score(a)));
    obbs.truncate(config.max_candidates);
    obbs
}

fn obb_rank_score(obb: &Obb) -> f32 {
    // Favor high coherence, strong gradient energy, and barcode-like aspect ratio (width >= height)
    let aspect = (obb.width / obb.height.max(1.0)).clamp(0.4, 8.0);
    let aspect_bonus = if aspect >= 1.1 { 1.25 } else { 0.85 };
    obb.coherence * obb.coherence * (obb.gradient_energy + 0.5).ln_1p() * obb.area().sqrt() * aspect_bonus
}

fn obbs_overlap_similar(a: &Obb, b: &Obb) -> bool {
    if angle_diff_mod_pi(a.angle, b.angle) > 0.35 {
        return false;
    }
    let dx = a.cx - b.cx;
    let dy = a.cy - b.cy;
    let dist = (dx * dx + dy * dy).sqrt();
    let avg_size = 0.25 * (a.width + b.width + a.height + b.height);
    dist < avg_size * 0.45
}

fn merge_collinear_obbs(obbs: &mut Vec<Obb>, max_angle_diff: f32) {
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for i in 0..obbs.len() {
            for j in (i + 1)..obbs.len() {
                let a = obbs[i];
                let b = obbs[j];
                if angle_diff_mod_pi(a.angle, b.angle) > max_angle_diff * 0.8 {
                    continue;
                }
                // Check alignment along shared scanline axis u and closeness along bar axis v
                let s = (2.0 * a.angle).sin() + (2.0 * b.angle).sin();
                let c = (2.0 * a.angle).cos() + (2.0 * b.angle).cos();
                let theta = normalize_angle_mod_pi(0.5 * s.atan2(c));
                let (ux, uy) = (theta.cos(), theta.sin());
                let (vx, vy) = (-theta.sin(), theta.cos());

                let dx = b.cx - a.cx;
                let dy = b.cy - a.cy;
                let du = (dx * ux + dy * uy).abs();
                let dv = (dx * vx + dy * vy).abs();

                let max_h = a.height.max(b.height);
                let combined_half_w = 0.5 * (a.width + b.width);
                let gap_u = du - combined_half_w;

                if dv < max_h * 0.45 && gap_u < max_h * 1.2 && (a.height / b.height).clamp(0.4, 2.5) == (a.height / b.height) {
                    // Combine bounding projections
                    let a_u = a.cx * ux + a.cy * uy;
                    let b_u = b.cx * ux + b.cy * uy;
                    let a_v = a.cx * vx + a.cy * vy;
                    let b_v = b.cx * vx + b.cy * vy;

                    let u_min = (a_u - a.width * 0.5).min(b_u - b.width * 0.5);
                    let u_max = (a_u + a.width * 0.5).max(b_u + b.width * 0.5);
                    let v_min = (a_v - a.height * 0.5).min(b_v - b.height * 0.5);
                    let v_max = (a_v + a.height * 0.5).max(b_v + b.height * 0.5);

                    let u_mid = 0.5 * (u_min + u_max);
                    let v_mid = 0.5 * (v_min + v_max);
                    obbs[i] = Obb {
                        cx: u_mid * ux + v_mid * vx,
                        cy: u_mid * uy + v_mid * vy,
                        width: u_max - u_min,
                        height: v_max - v_min,
                        angle: theta,
                        coherence: a.coherence.max(b.coherence),
                        gradient_energy: 0.5 * (a.gradient_energy + b.gradient_energy),
                    };
                    obbs.remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
    }
}

/// Fast separable 5x5 box smoothing (averages over [-2, +2] radius).
fn box_smooth_5x5(src: &[f32], dst: &mut Vec<f32>, w: usize, h: usize) {
    let mut tmp = vec![0.0f32; w * h];
    dst.resize(w * h, 0.0);

    // Horizontal pass
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let x0 = x.saturating_sub(2);
            let x1 = (x + 2).min(w - 1);
            let mut sum = 0.0f32;
            for xi in x0..=x1 {
                sum += src[row + xi];
            }
            tmp[row + x] = sum / ((x1 - x0 + 1) as f32);
        }
    }

    // Vertical pass
    for y in 0..h {
        let y0 = y.saturating_sub(2);
        let y1 = (y + 2).min(h - 1);
        let inv = 1.0 / ((y1 - y0 + 1) as f32);
        for x in 0..w {
            let mut sum = 0.0f32;
            for yi in y0..=y1 {
                sum += tmp[yi * w + x];
            }
            dst[y * w + x] = sum * inv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::FRAC_PI_4;

    #[test]
    fn locates_rotated_synthetic_bars() {
        // Render a 45-degree synthetic barcode patch on a 320x240 white background
        let w = 320u32;
        let h = 240u32;
        let mut luma = vec![240u8; (w * h) as usize];
        let angle = FRAC_PI_4; // 45 degrees
        let (ux, uy) = (angle.cos(), angle.sin());
        let (vx, vy) = (-angle.sin(), angle.cos());
        let cx = 160.0f32;
        let cy = 120.0f32;

        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let u = dx * ux + dy * uy;
                let v = dx * vx + dy * vy;
                if u.abs() < 80.0 && v.abs() < 28.0 {
                    let stripe = ((u + 80.0) / 3.0) as i32;
                    if stripe % 2 == 0 {
                        luma[(y * w + x) as usize] = 20;
                    }
                }
            }
        }

        let view = ImageView::from_luma(&luma, w, h);
        let mut scratch = LocatorScratch::default();
        let obbs = locate_barcodes(&view, &LocatorConfig::default(), &mut scratch);
        assert!(!obbs.is_empty(), "Expected to locate 45-deg barcode");
        let top = obbs[0];
        assert!(
            angle_diff_mod_pi(top.angle, angle) < 0.12,
            "Angle mismatch: got {} vs expected {}",
            top.angle,
            angle
        );
        assert!((top.cx - cx).abs() < 15.0 && (top.cy - cy).abs() < 15.0);
    }
}
