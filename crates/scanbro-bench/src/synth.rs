//! Deterministic synthetic 2D barcode renderer & physically realistic degradation generator.

use scanbro_core::{ImageView, Symbology};
use scanbro_symbologies::encode_symbology;

/// Owned synthetic test image (8-bit luma + optional packed 24-bit RGB).
pub struct SynthImage {
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
    pub rgb: Option<Vec<u8>>,
}

impl SynthImage {
    pub fn view(&self) -> ImageView<'_> {
        let mut v = ImageView::from_luma(&self.luma, self.width, self.height);
        if let Some(rgb) = &self.rgb {
            v = v.with_rgb(rgb, self.width as usize * 3);
        }
        v
    }
}

/// Physical degradation parameters applied to a rendered 1D barcode.
#[derive(Debug, Clone)]
pub struct Degradation {
    pub width: u32,
    pub height: u32,
    pub px_per_mod: f32,
    pub bar_height_px: f32,
    pub angle_deg: f32,
    /// Uniform ink spread in modules (`+0.25` = thickened bars, `-0.25` = thinned bars).
    pub ink_spread_mods: f32,
    /// Optical Gaussian defocus blur standard deviation in pixels.
    pub blur_sigma_px: f32,
    /// Linear motion blur length in pixels along the barcode scan axis.
    pub motion_blur_px: usize,
    /// Oblique perspective height ratio `h_right / h_left` (`1.0` = flat, `1.6` = strong yaw).
    pub perspective_ratio: f32,
    /// Cylindrical wrap half-angle in degrees (`0.0` = flat, `55.0` = 110-deg wrap on a can).
    pub cylinder_half_angle_deg: f32,
    /// Specular glare streak (`(u_frac_center, half_width_frac, v_tilt)` where whiteout hits 255).
    pub glare_streak: Option<(f32, f32, f32)>,
    /// Diagonal shadow illumination ratio (`1.0` = uniform, `0.25` = 4:1 diagonal shadow).
    pub shadow_min_illum: f32,
    /// Diagonal scratch across bars (`true` = white scratch cutting across 65% of bar height).
    pub diagonal_scratch: bool,
    /// White bars on dark matte-black packaging.
    pub inverted: bool,
    /// Render red bars `(220, 25, 25)` on white `(245, 245, 245)` in RGB.
    pub red_ink_rgb: bool,
    /// High-ISO additive Gaussian noise std dev in `[0..255]` units.
    pub noise_std: f32,
    /// Deterministic PRNG seed.
    pub seed: u64,
}

impl Default for Degradation {
    fn default() -> Self {
        Self {
            width: 640,
            height: 400,
            px_per_mod: 3.5,
            bar_height_px: 100.0,
            angle_deg: 0.0,
            ink_spread_mods: 0.0,
            blur_sigma_px: 0.0,
            motion_blur_px: 0,
            perspective_ratio: 1.0,
            cylinder_half_angle_deg: 0.0,
            glare_streak: None,
            shadow_min_illum: 1.0,
            diagonal_scratch: false,
            inverted: false,
            red_ink_rgb: false,
            noise_std: 0.0,
            seed: 42,
        }
    }
}

/// Deterministic XorShift64 PRNG.
pub struct Rng(pub u64);

impl Rng {
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0.max(1);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / ((1u64 << 24) as f32)
    }

    /// Approximate standard normal N(0, 1) via Irwin-Hall (sum of 12 uniforms - 6).
    #[inline]
    pub fn next_gaussian(&mut self) -> f32 {
        let mut s = 0.0f32;
        for _ in 0..12 {
            s += self.next_f32();
        }
        s - 6.0
    }
}

/// Render a physically degraded synthetic 1D barcode image.
pub fn render_degraded_barcode(
    symbology: Symbology,
    payload: &str,
    deg: &Degradation,
) -> SynthImage {
    let bits = encode_symbology(symbology, payload).expect("Valid test payload");
    let total_mods = bits.len() as f32;
    let body_w = total_mods * deg.px_per_mod;
    let body_h = deg.bar_height_px;

    let rad = deg.angle_deg.to_radians();
    let (ux, uy) = (rad.cos(), rad.sin());
    let (vx, vy) = (-rad.sin(), rad.cos());

    // Ensure canvas fits the rotated barcode + quiet zones cleanly without clipping outer bars
    let need_w = ((body_w * ux.abs() + body_h * vx.abs()) * 1.32).ceil() as usize;
    let need_h = ((body_w * uy.abs() + body_h * vy.abs()) * 1.32).ceil() as usize;
    let w = (deg.width as usize).max(need_w);
    let h = (deg.height as usize).max(need_h);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;

    // Precompute continuous bar darkness with exact ink spread (in module coordinates)
    let sample_bar = |mod_pos: f32| -> f32 {
        if mod_pos < 0.0 || mod_pos >= total_mods {
            return 0.0; // quiet zone / paper
        }
        // Apply ink spread by checking distance to nearest bar module edge
        let idx = mod_pos.floor() as isize;
        let frac = mod_pos - idx as f32;
        let cur = bits[idx as usize];
        let prev = if idx > 0 { bits[(idx - 1) as usize] } else { 0 };
        let next = if (idx as usize + 1) < bits.len() {
            bits[(idx + 1) as usize]
        } else {
            0
        };
        let half_spread = deg.ink_spread_mods * 0.5;
        let is_bar = if cur == 1 {
            // Shrink bar if negative ink spread
            if half_spread < 0.0 {
                let s = -half_spread;
                !((prev == 0 && frac < s) || (next == 0 && (1.0 - frac) < s))
            } else {
                true
            }
        } else {
            // Dilate neighbor bars into space if positive ink spread
            if half_spread > 0.0 {
                (prev == 1 && frac < half_spread) || (next == 1 && (1.0 - frac) < half_spread)
            } else {
                false
            }
        };
        if is_bar { 1.0 } else { 0.0 }
    };

    let bg_base = if deg.inverted { 0.10f32 } else { 0.94f32 };
    let bar_base = if deg.inverted { 0.92f32 } else { 0.08f32 };

    let mut img_f = vec![bg_base; w * h];
    let mut rgb_f: Option<Vec<[f32; 3]>> = if deg.red_ink_rgb {
        Some(vec![[0.95, 0.95, 0.95]; w * h])
    } else {
        None
    };

    let cyl_phi = deg.cylinder_half_angle_deg.to_radians();
    let has_cyl = cyl_phi > 0.02;
    let has_persp = (deg.perspective_ratio - 1.0).abs() > 1e-3;
    let r = deg.perspective_ratio;

    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let u = dx * ux + dy * uy;
            let v = dx * vx + dy * vy;

            // Projective or cylindrical inverse mapping from image (u, v) to barcode surface (t_u, t_v)
            let half_w = body_w * 0.5;
            let half_h = body_h * 0.5;

            let mut lambert = 1.0f32;
            let inside_u = u.abs() <= half_w;
            if !inside_u {
                continue;
            }

            let x_norm = (u + half_w) / body_w; // [0, 1]
            let (surf_t, local_half_h) = if has_persp {
                // Inverse of x_norm(t) = t / ((1-t)*r + t) => t = (x_norm * r) / (1 + x_norm * (r - 1))
                let t = (x_norm * r) / (1.0 + x_norm * (r - 1.0));
                // Apparent height scales linearly with 1/Z: h_left = 1/(r^0.5), h_right = r^0.5
                let h_scale = (1.0 - x_norm) * (1.0 / r.sqrt()) + x_norm * r.sqrt();
                (t, half_h * h_scale)
            } else if has_cyl {
                // Image coord in [-1, 1] -> cylinder arc angle in [-phi, +phi]
                let x_c = x_norm * 2.0 - 1.0;
                let s_val = (x_c * cyl_phi.sin()).clamp(-0.999, 0.999);
                let angle_c = s_val.asin();
                let u_surf = angle_c / cyl_phi; // [-1, 1]
                lambert = (0.55 + 0.45 * angle_c.cos()).clamp(0.45, 1.0);
                (0.5 * (u_surf + 1.0), half_h)
            } else {
                (x_norm, half_h)
            };

            if v.abs() > local_half_h {
                continue;
            }

            let mod_pos = surf_t * total_mods;
            let darkness = sample_bar(mod_pos);

            // Diagonal scratch cutting across barcode bars (simulates physical scuff / sticker tear)
            let scratched = if deg.diagonal_scratch {
                let diag = (x_norm - 0.5) * 0.9 - (v / (2.0 * local_half_h.max(1.0)));
                diag.abs() < 0.075
            } else {
                false
            };

            if let Some(rgb_buf) = &mut rgb_f {
                // Red ink on white: R stays bright (0.86), G & B drop (0.10) -> weak luma contrast!
                let mut col = if darkness > 0.5 && !scratched {
                    [0.88 * lambert, 0.08 * lambert, 0.08 * lambert]
                } else {
                    [0.95 * lambert, 0.95 * lambert, 0.95 * lambert]
                };
                // Shadow gradient
                if deg.shadow_min_illum < 0.99 {
                    let g = (x as f32 / w as f32 + y as f32 / h as f32) * 0.5;
                    let illum = deg.shadow_min_illum + (1.0 - deg.shadow_min_illum) * g;
                    col[0] *= illum;
                    col[1] *= illum;
                    col[2] *= illum;
                }
                rgb_buf[y * w + x] = col;
                // BT.601 luma
                img_f[y * w + x] = 0.299 * col[0] + 0.587 * col[1] + 0.114 * col[2];
            } else {
                let mut val = if scratched {
                    bg_base
                } else {
                    bg_base + darkness * (bar_base - bg_base)
                };
                val *= lambert;
                img_f[y * w + x] = val;
            }
        }
    }

    // Apply uneven diagonal shadow illumination gradient across full image
    if deg.shadow_min_illum < 0.99 && !deg.red_ink_rgb {
        for y in 0..h {
            for x in 0..w {
                let g = 0.65 * (x as f32 / w as f32) + 0.35 * (y as f32 / h as f32);
                let illum = deg.shadow_min_illum + (1.0 - deg.shadow_min_illum) * g;
                img_f[y * w + x] *= illum;
            }
        }
    }

    // Apply specular glare streak (saturated whiteout hotspot across glossy wrapper)
    if let Some((u_center, u_half, tilt)) = deg.glare_streak {
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let u = (dx * ux + dy * uy) / body_w; // [-0.5, 0.5]
                let v = (dx * vx + dy * vy) / body_h; // [-0.5, 0.5]
                let dist = (u - (u_center + tilt * v)).abs();
                if dist < u_half {
                    let boost = 1.0 - (dist / u_half).powi(2);
                    img_f[y * w + x] = (img_f[y * w + x] + boost * 1.1).clamp(0.0, 1.0);
                }
            }
        }
    }

    // Apply 2D Gaussian optical defocus blur
    if deg.blur_sigma_px > 0.15 {
        img_f = gaussian_blur_2d(&img_f, w, h, deg.blur_sigma_px);
    }

    // Apply directional linear motion blur along barcode scan axis
    if deg.motion_blur_px >= 3 {
        img_f = motion_blur_2d(&img_f, w, h, deg.motion_blur_px, ux, uy);
    }

    // Apply additive high-ISO Gaussian noise
    let mut rng = Rng(deg.seed);
    if deg.noise_std > 0.01 {
        let std_norm = deg.noise_std / 255.0;
        for v in &mut img_f {
            *v = (*v + rng.next_gaussian() * std_norm).clamp(0.0, 1.0);
        }
    }

    let luma: Vec<u8> = img_f
        .iter()
        .map(|&v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect();

    let rgb = rgb_f.map(|buf| {
        let mut out = Vec::with_capacity(w * h * 3);
        for [r, g, b] in buf {
            out.push((r.clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push((g.clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push((b.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        out
    });

    SynthImage {
        width: w as u32,
        height: h as u32,
        luma,
        rgb,
    }
}

/// Generate non-barcode adversarial negative images (blinds, vents, checkerboards, dense stripes,
/// random noise, and truncated partial bar clutter) to test zero-misread guarantees!
pub fn render_negative_clutter(kind: usize, seed: u64) -> SynthImage {
    let w = 480u32;
    let h = 320u32;
    let mut luma = vec![220u8; (w * h) as usize];
    let mut rng = Rng(seed.wrapping_add(1337));

    match kind % 6 {
        0 => {
            // Venetian blinds / radiator grille (periodic uniform stripes)
            let pitch = 4 + (rng.next_u64() % 10) as u32;
            let angle = (rng.next_f32() - 0.5) * 1.4;
            let (ux, uy) = (angle.cos(), angle.sin());
            for y in 0..h {
                for x in 0..w {
                    let u = x as f32 * ux + y as f32 * uy;
                    let stripe = (u.rem_euclid(pitch as f32 * 2.0)) < pitch as f32;
                    luma[(y * w + x) as usize] = if stripe { 35 } else { 225 };
                }
            }
        }
        1 => {
            // Random-width vertical stripes (adversarial barcode-like clutter!)
            let mut x = 20usize;
            let mut dark = true;
            while x < w as usize - 20 {
                let rw = 2 + (rng.next_u64() % 12) as usize;
                let end = (x + rw).min(w as usize - 20);
                for y in 60..(h as usize - 60) {
                    for xi in x..end {
                        luma[y * w as usize + xi] = if dark { 25 } else { 235 };
                    }
                }
                dark = !dark;
                x = end;
            }
        }
        2 => {
            // High-frequency random salt-and-pepper / Gaussian noise
            for v in &mut luma {
                *v = (rng.next_u64() & 0xFF) as u8;
            }
        }
        3 => {
            // Checkerboard / woven fabric texture
            let cell = 3 + (rng.next_u64() % 8) as u32;
            for y in 0..h {
                for x in 0..w {
                    let on = ((x / cell) + (y / cell)) % 2 == 0;
                    luma[(y * w + x) as usize] = if on { 30 } else { 230 };
                }
            }
        }
        4 => {
            // Pseudo-text lines (horizontal rows of varying short vertical strokes)
            for row in (40..280).step_by(24) {
                for x in 40..440 {
                    let draw = (rng.next_u64() % 3) == 0;
                    if draw {
                        for dy in 0..14 {
                            luma[(row + dy) * w as usize + x] = 40;
                        }
                    }
                }
            }
        }
        _ => {
            // Truncated partial random bars with no quiet zones (adversarial ITF/Code39 trap)
            let mut x = 0usize;
            let mut dark = true;
            while x < w as usize {
                let rw = if (rng.next_u64() % 3) == 0 { 9 } else { 3 };
                let end = (x + rw).min(w as usize);
                for y in 40..(h as usize - 40) {
                    for xi in x..end {
                        luma[y * w as usize + xi] = if dark { 20 } else { 235 };
                    }
                }
                dark = !dark;
                x = end;
            }
        }
    }

    SynthImage {
        width: w,
        height: h,
        luma,
        rgb: None,
    }
}

fn gaussian_blur_2d(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil() as usize;
    let mut k = Vec::with_capacity(2 * r + 1);
    let mut sum = 0.0f32;
    let inv2s2 = 1.0 / (2.0 * sigma * sigma);
    for i in -(r as isize)..=(r as isize) {
        let v = (-(i * i) as f32 * inv2s2).exp();
        k.push(v);
        sum += v;
    }
    for v in &mut k {
        *v /= sum;
    }

    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, &kw) in k.iter().enumerate() {
                let xi = (x as isize + ki as isize - r as isize).clamp(0, (w - 1) as isize) as usize;
                acc += src[row + xi] * kw;
            }
            tmp[row + x] = acc;
        }
    }
    let mut dst = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, &kw) in k.iter().enumerate() {
                let yi = (y as isize + ki as isize - r as isize).clamp(0, (h - 1) as isize) as usize;
                acc += tmp[yi * w + x] * kw;
            }
            dst[y * w + x] = acc;
        }
    }
    dst
}

fn motion_blur_2d(src: &[f32], w: usize, h: usize, len: usize, ux: f32, uy: f32) -> Vec<f32> {
    let mut dst = vec![0.0f32; w * h];
    let half = (len as f32 - 1.0) * 0.5;
    let inv = 1.0 / len as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f32;
            for s in 0..len {
                let off = s as f32 - half;
                let sx = (x as f32 + off * ux).round().clamp(0.0, (w - 1) as f32) as usize;
                let sy = (y as f32 + off * uy).round().clamp(0.0, (h - 1) as f32) as usize;
                acc += src[sy * w + sx];
            }
            dst[y * w + x] = acc * inv;
        }
    }
    dst
}
