//! Sub-pixel edge extraction using prominence-gated local extrema and local midpoint crossing.
//!
//! By locating edges at the midpoint between adjacent local peaks and valleys rather than a
//! fixed global threshold, this extractor preserves narrow bars and spaces even when optical
//! blur reduces their contrast well below 50%.

/// A single alternating bar or space run with sub-pixel start/end coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Run {
    pub is_bar: bool,
    pub start: f32,
    pub width: f32,
    /// Local reflectance contrast `(peak - valley)` supporting this run.
    pub contrast: f32,
}

#[derive(Debug, Clone, Copy)]
struct Extremum {
    idx: usize,
    val: f32,
    is_peak: bool,
}

/// Extract sub-pixel alternating bar/space runs from a normalized `[0.0, 1.0]` waveform
/// (`0.0 = black bar`, `1.0 = white space`).
pub fn extract_subpixel_runs(sig: &[f32], min_prominence: f32) -> Vec<Run> {
    let n = sig.len();
    if n < 8 {
        return Vec::new();
    }

    let mut extrema: Vec<Extremum> = Vec::with_capacity(n / 4);

    // Initialize state by scanning for the first clear move >= min_prominence
    let mut min_idx = 0usize;
    let mut min_val = sig[0];
    let mut max_idx = 0usize;
    let mut max_val = sig[0];
    let mut looking_for_peak = None;
    let mut start_i = 1usize;

    for i in 1..n {
        let v = sig[i];
        if v < min_val {
            min_val = v;
            min_idx = i;
        }
        if v > max_val {
            max_val = v;
            max_idx = i;
        }
        if max_val - min_val >= min_prominence {
            if max_idx < min_idx {
                // Saw peak first, then dropped to valley
                extrema.push(Extremum {
                    idx: max_idx,
                    val: max_val,
                    is_peak: true,
                });
                looking_for_peak = Some(false);
                start_i = i;
            } else {
                // Saw valley first, then rose to peak
                extrema.push(Extremum {
                    idx: min_idx,
                    val: min_val,
                    is_peak: false,
                });
                looking_for_peak = Some(true);
                start_i = i;
            }
            break;
        }
    }

    let Some(mut seek_peak) = looking_for_peak else {
        return Vec::new();
    };

    let mut cur_idx = start_i;
    let mut cur_val = sig[start_i];

    for i in (start_i + 1)..n {
        let v = sig[i];
        if seek_peak {
            if v >= cur_val {
                cur_val = v;
                cur_idx = i;
            } else if cur_val - v >= min_prominence {
                extrema.push(Extremum {
                    idx: cur_idx,
                    val: cur_val,
                    is_peak: true,
                });
                seek_peak = false;
                cur_idx = i;
                cur_val = v;
            }
        } else if v <= cur_val {
            cur_val = v;
            cur_idx = i;
        } else if v - cur_val >= min_prominence {
            extrema.push(Extremum {
                idx: cur_idx,
                val: cur_val,
                is_peak: false,
            });
            seek_peak = true;
            cur_idx = i;
            cur_val = v;
        }
    }
    extrema.push(Extremum {
        idx: cur_idx,
        val: cur_val,
        is_peak: seek_peak,
    });

    if extrema.len() < 3 {
        return Vec::new();
    }

    // Compute exact sub-pixel crossing between every pair of consecutive alternating extrema
    let mut edges: Vec<(f32, f32)> = Vec::with_capacity(extrema.len() - 1);
    for pair in extrema.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let mid = 0.5 * (a.val + b.val);
        let contrast = (a.val - b.val).abs();
        let pos = find_crossing(sig, a.idx, b.idx, mid, a.is_peak);
        edges.push((pos, contrast));
    }

    // Build alternating runs:
    // Leading quiet zone (0 .. edges[0]) has polarity of extrema[0]
    let mut runs = Vec::with_capacity(edges.len() + 1);
    runs.push(Run {
        is_bar: !extrema[0].is_peak,
        start: 0.0,
        width: edges[0].0.max(0.5),
        contrast: edges[0].1,
    });

    for k in 0..(edges.len() - 1) {
        let is_bar = !extrema[k + 1].is_peak;
        let start = edges[k].0;
        let end = edges[k + 1].0;
        let width = (end - start).max(0.25);
        let contrast = 0.5 * (edges[k].1 + edges[k + 1].1);
        runs.push(Run {
            is_bar,
            start,
            width,
            contrast,
        });
    }

    // Trailing quiet zone (edges.last() .. n-1)
    let last_edge = edges[edges.len() - 1];
    let last_ext = extrema[extrema.len() - 1];
    runs.push(Run {
        is_bar: !last_ext.is_peak,
        start: last_edge.0,
        width: ((n - 1) as f32 - last_edge.0).max(0.5),
        contrast: last_edge.1,
    });

    runs
}

/// Find the sub-pixel index between `i0` and `i1` where `sig` crosses `mid`.
#[inline]
fn find_crossing(sig: &[f32], i0: usize, i1: usize, mid: f32, falling: bool) -> f32 {
    if i1 <= i0 {
        return i0 as f32;
    }
    if falling {
        for i in i0..i1 {
            let v0 = sig[i];
            let v1 = sig[i + 1];
            if v0 >= mid && v1 <= mid {
                let denom = v0 - v1;
                let frac = if denom > 1e-6 {
                    ((v0 - mid) / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                return i as f32 + frac;
            }
        }
    } else {
        for i in i0..i1 {
            let v0 = sig[i];
            let v1 = sig[i + 1];
            if v0 <= mid && v1 >= mid {
                let denom = v1 - v0;
                let frac = if denom > 1e-6 {
                    ((mid - v0) / denom).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                return i as f32 + frac;
            }
        }
    }
    0.5 * (i0 + i1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_shallow_blurred_narrow_space() {
        // Two wide dark bars separated by a blurred narrow space peaking at only 0.35!
        let mut sig = vec![1.0f32; 60];
        for i in 10..22 {
            sig[i] = 0.05;
        }
        sig[22] = 0.20;
        sig[23] = 0.35; // blurred narrow space below 0.5!
        sig[24] = 0.20;
        for i in 25..37 {
            sig[i] = 0.05;
        }
        let runs = extract_subpixel_runs(&sig, 0.12);
        // Expect: space(qz), bar, narrow space, bar, space(qz) = 5 runs!
        assert_eq!(runs.len(), 5, "Runs: {runs:?}");
        assert!(!runs[0].is_bar);
        assert!(runs[1].is_bar);
        assert!(!runs[2].is_bar);
        assert!(runs[3].is_bar);
        assert!(!runs[4].is_bar);
    }
}
