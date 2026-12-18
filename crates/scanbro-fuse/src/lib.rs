//! Stage 5: Temporal Multi-Frame Tracking, Waveform Super-Resolution, LLR Fusion,
//! Zero-Misread Consensus Guardrails, and Camera Policy Control.

pub mod camera_control;

use scanbro_decode::{
    decode_waveform,
    edges::extract_subpixel_runs,
    tier1_e2e::{extract_ean13_halves, stitch_ean13_halves, DecoderOptions, Ean13Half, RawDecode},
    tier2_soft::{compute_ean13_llr_grid, solve_ean13_viterbi, Ean13LlrGrid},
    CascadeDepth, Stage4Outcome,
};
use scanbro_signal::{estimate_subpixel_lag, normalize_rolling_envelope, sample_1d_linear, shift_line_linear};
use scanbro_types::{angle_diff_mod_pi, DecodeTier, Obb, Polarity, Symbology};

/// Fixed canonical length for temporally stacked 1D waveforms.
const FUSE_WAVEFORM_LEN: usize = 512;

/// Configuration for Stage 5 temporal fusion & consensus.
#[derive(Debug, Clone, Copy)]
pub struct FusionConfig {
    /// Maximum frames retained in the rolling waveform super-resolution ring buffer.
    pub max_waveform_history: usize,
    /// Time (ms) before an unseen OBB track is pruned.
    pub track_timeout_ms: u64,
    /// Maximum time window (ms) for multi-frame weak-symbology consensus.
    pub consensus_window_ms: u64,
    /// Minimum identical frames required for weak/unchecked symbologies (ITF, Code 39, Codabar).
    pub weak_symbology_min_frames: u8,
    /// Minimum identical frames required for low-confidence Tier 2 soft decodes.
    pub tier2_low_conf_min_frames: u8,
}

impl Default for FusionConfig {
    fn default() -> Self {
        Self {
            max_waveform_history: 10,
            track_timeout_ms: 800,
            consensus_window_ms: 650,
            weak_symbology_min_frames: 2,
            tier2_low_conf_min_frames: 2,
        }
    }
}

#[derive(Debug, Clone)]
struct StoredWaveform {
    samples: Vec<f32>,
    weight: f32,
}

#[derive(Debug, Clone)]
struct VoteEntry {
    symbology: Symbology,
    payload: String,
    count: u8,
    last_ms: u64,
}

/// Persistent multi-frame state for a single tracked barcode OBB.
#[derive(Debug, Clone)]
pub struct TrackState {
    pub id: u64,
    pub obb: Obb,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub last_motion_px: f32,
    pub decoded: bool,
    waveforms: Vec<StoredWaveform>,
    halves: Vec<Ean13Half>,
    llr_grid: Option<Ean13LlrGrid>,
    votes: Vec<VoteEntry>,
}

/// Result returned when Stage 5 verifies a decode candidate (either single-frame consensus or temporally fused).
#[derive(Debug, Clone)]
pub struct VerifiedTrackDecode {
    pub track_id: u64,
    pub outcome: Stage4Outcome,
    pub frames_fused: u8,
}

/// Multi-frame OBB tracker, temporal waveform super-resolver, and zero-misread consensus engine.
#[derive(Debug, Default)]
pub struct TemporalFusionEngine {
    config: FusionConfig,
    next_track_id: u64,
    tracks: Vec<TrackState>,
}

impl TemporalFusionEngine {
    pub fn new(config: FusionConfig) -> Self {
        Self {
            config,
            next_track_id: 1,
            tracks: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.tracks.clear();
    }

    pub fn active_tracks(&self) -> &[TrackState] {
        &self.tracks
    }

    /// Prune expired tracks that have left the viewfinder.
    pub fn prune_stale(&mut self, now_ms: u64) {
        let timeout = self.config.track_timeout_ms;
        self.tracks
            .retain(|t| now_ms.saturating_sub(t.last_seen_ms) <= timeout);
    }

    /// Associate a detected OBB with an existing track or create a new track.
    /// Returns `(track_id, tracked_undecoded_ms, motion_px)`.
    pub fn associate_obb(&mut self, obb: Obb, now_ms: u64) -> (u64, u64, f32) {
        let mut best_idx: Option<usize> = None;
        let mut best_cost = f32::INFINITY;

        for (idx, track) in self.tracks.iter().enumerate() {
            if angle_diff_mod_pi(track.obb.angle, obb.angle) > 0.45 {
                continue;
            }
            let dx = track.obb.cx - obb.cx;
            let dy = track.obb.cy - obb.cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let scale = 0.5 * (track.obb.width + obb.width).max(32.0);
            let size_ratio = (track.obb.width / obb.width.max(1.0)).max(obb.width / track.obb.width.max(1.0));
            if dist < scale * 0.55 && size_ratio < 1.65 {
                let cost = dist / scale + 0.4 * (size_ratio - 1.0);
                if cost < best_cost {
                    best_cost = cost;
                    best_idx = Some(idx);
                }
            }
        }

        if let Some(idx) = best_idx {
            let t = &mut self.tracks[idx];
            let dx = obb.cx - t.obb.cx;
            let dy = obb.cy - t.obb.cy;
            let motion = (dx * dx + dy * dy).sqrt();
            t.obb = obb;
            t.last_seen_ms = now_ms;
            t.last_motion_px = motion;
            let undecoded_ms = if t.decoded {
                0
            } else {
                now_ms.saturating_sub(t.first_seen_ms)
            };
            (t.id, undecoded_ms, motion)
        } else {
            let id = self.next_track_id;
            self.next_track_id += 1;
            self.tracks.push(TrackState {
                id,
                obb,
                first_seen_ms: now_ms,
                last_seen_ms: now_ms,
                last_motion_px: 0.0,
                decoded: false,
                waveforms: Vec::with_capacity(self.config.max_waveform_history),
                halves: Vec::new(),
                llr_grid: None,
                votes: Vec::new(),
            });
            (id, 0, 0.0)
        }
    }

    /// Submit a single-frame Stage 4 outcome to the Zero-Misread Consensus Engine.
    /// Returns `Some(VerifiedTrackDecode)` only once symbology-specific consensus is satisfied.
    pub fn submit_decode(
        &mut self,
        track_id: u64,
        outcome: Stage4Outcome,
        now_ms: u64,
        code39_mod43_enabled: bool,
    ) -> Option<VerifiedTrackDecode> {
        let required_frames = self.required_frames_for(&outcome, code39_mod43_enabled);
        let window = self.config.consensus_window_ms;

        let track = self.tracks.iter_mut().find(|t| t.id == track_id)?;
        track
            .votes
            .retain(|v| now_ms.saturating_sub(v.last_ms) <= window);

        let count = if let Some(entry) = track
            .votes
            .iter_mut()
            .find(|v| v.symbology == outcome.decode.symbology && v.payload == outcome.decode.payload)
        {
            entry.count = entry.count.saturating_add(1);
            entry.last_ms = now_ms;
            entry.count
        } else {
            track.votes.push(VoteEntry {
                symbology: outcome.decode.symbology,
                payload: outcome.decode.payload.clone(),
                count: 1,
                last_ms: now_ms,
            });
            1
        };

        if count >= required_frames {
            track.decoded = true;
            Some(VerifiedTrackDecode {
                track_id,
                outcome,
                frames_fused: count,
            })
        } else {
            None
        }
    }

    /// Ingest an undecoded (or noisy/glare-damaged) frame's waveform into the track's temporal
    /// super-resolution buffer, LLR accumulator, and temporal half-code stitcher, attempting
    /// multi-frame fused recovery!
    pub fn fuse_and_recover(
        &mut self,
        track_id: u64,
        norm_waveform: &[f32],
        glare_ratio: f32,
        blur_sigma_samples: f32,
        polarity: Polarity,
        opts: &DecoderOptions,
        now_ms: u64,
    ) -> Option<VerifiedTrackDecode> {
        let max_hist = self.config.max_waveform_history;
        let track = self.tracks.iter_mut().find(|t| t.id == track_id)?;

        // 1. Resample waveform to canonical length and append with inverse-glare/sharpness weight
        let resampled = resample_1d(norm_waveform, FUSE_WAVEFORM_LEN);
        let glare_w = (1.0 - glare_ratio).clamp(0.1, 1.0);
        let sharp_w = (1.0 / (1.0 + blur_sigma_samples * 0.5)).clamp(0.15, 1.0);
        let weight = glare_w * glare_w * sharp_w;

        if track.waveforms.len() >= max_hist {
            track.waveforms.remove(0);
        }
        track.waveforms.push(StoredWaveform {
            samples: resampled,
            weight,
        });

        // 2. Collect high-confidence partial EAN-13 halves for temporal half-code stitching across frames
        if opts.enable_ean_upc {
            let runs = extract_subpixel_runs(norm_waveform, 0.11);
            let new_halves = extract_ean13_halves(&runs);
            for h in new_halves {
                if h.confidence < 0.76 {
                    continue;
                }
                if track.halves.len() >= 12 {
                    track.halves.remove(0);
                }
                track.halves.push(h);
            }
            if track.halves.len() >= 2 {
                if let Some(stitched) = stitch_ean13_halves(&track.halves, opts.upca_as_12_digits) {
                    if stitched.confidence >= 0.78 {
                        let votes = record_vote(
                            &mut track.votes,
                            stitched.symbology,
                            &stitched.payload,
                            now_ms,
                            self.config.consensus_window_ms,
                        );
                        if votes >= 2 || stitched.confidence >= 0.88 {
                            let frames = (track.waveforms.len() as u8).max(2);
                            track.decoded = true;
                            return Some(VerifiedTrackDecode {
                                track_id,
                                outcome: Stage4Outcome {
                                    decode: stitched,
                                    tier: DecodeTier::TemporalFused,
                                    polarity,
                                },
                                frames_fused: frames,
                            });
                        }
                    }
                }
            }
        }

        // 3. Temporal Waveform Super-Resolution Stacking (requires >= 2 frames)
        if track.waveforms.len() >= 2 {
            let fused_sig = stack_aligned_waveforms(&track.waveforms);
            let frames = track.waveforms.len() as u8;
            if let Some(mut hit) =
                decode_waveform(&fused_sig, polarity, opts, CascadeDepth::RealtimeResilient)
            {
                hit.tier = DecodeTier::TemporalFused;
                let sym = hit.decode.symbology;
                let is_strong = matches!(
                    sym,
                    Symbology::Ean13 | Symbology::UpcA | Symbology::Code128 | Symbology::Code93
                ) || (sym == Symbology::Code39 && opts.code39_require_mod43);
                let votes = record_vote(
                    &mut track.votes,
                    sym,
                    &hit.decode.payload,
                    now_ms,
                    self.config.consensus_window_ms,
                );
                if (is_strong && hit.decode.confidence >= 0.88)
                    || votes >= self.config.weak_symbology_min_frames.max(2)
                {
                    track.decoded = true;
                    return Some(VerifiedTrackDecode {
                        track_id,
                        outcome: hit,
                        frames_fused: frames,
                    });
                }
            }
        }

        // 4. Multi-Frame Soft LLR Accumulation for severely degraded EAN-13 / UPC-A
        if opts.enable_ean_upc {
            if let Some(grid) = compute_ean13_llr_grid(norm_waveform) {
                match &mut track.llr_grid {
                    Some(acc) => acc.accumulate(&grid),
                    None => track.llr_grid = Some(grid),
                }
                if let Some(acc) = &track.llr_grid {
                    if acc.frames_accumulated >= 2 {
                        if let Some((digits, _score, margin)) = solve_ean13_viterbi(acc) {
                            if margin >= 0.30 && acc.guard_corr >= 0.60 {
                                let ean_str: String =
                                    digits.iter().map(|&d| (b'0' + d) as char).collect();
                                let (symbology, payload) =
                                    if opts.upca_as_12_digits && digits[0] == 0 {
                                        (Symbology::UpcA, ean_str[1..].to_string())
                                    } else {
                                        (Symbology::Ean13, ean_str)
                                    };
                                let frames = acc.frames_accumulated;
                                let raw = RawDecode {
                                    raw_bytes: payload.as_bytes().to_vec(),
                                    payload,
                                    symbology,
                                    confidence: (0.65 + (margin * 0.15).min(0.30)).clamp(0.65, 0.96),
                                    gs1_elements: Vec::new(),
                                    start_pos: acc.start_pos,
                                    end_pos: acc.end_pos,
                                    module_width_samples: acc.mod_w,
                                };
                                let votes = record_vote(
                                    &mut track.votes,
                                    raw.symbology,
                                    &raw.payload,
                                    now_ms,
                                    self.config.consensus_window_ms,
                                );
                                if votes >= 2 || (frames >= 3 && margin >= 0.45) {
                                    track.decoded = true;
                                    return Some(VerifiedTrackDecode {
                                        track_id,
                                        outcome: Stage4Outcome {
                                            decode: raw,
                                            tier: DecodeTier::TemporalFused,
                                            polarity,
                                        },
                                        frames_fused: frames,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        None
    }

    fn required_frames_for(&self, outcome: &Stage4Outcome, code39_mod43: bool) -> u8 {
        let sym = outcome.decode.symbology;
        let has_checksum = sym.has_mandatory_checksum()
            || (sym == Symbology::Code39 && code39_mod43);
        if !has_checksum {
            return self.config.weak_symbology_min_frames.max(2);
        }
        // Short 1-check-digit symbologies (EAN-8, UPC-E) always require 2 agreeing video frames
        // to eliminate random single-frame collisions on curved/cluttered labels.
        if matches!(sym, Symbology::Ean8 | Symbology::UpcE) {
            return self.config.tier2_low_conf_min_frames.max(2);
        }
        // Strong checked symbologies (EAN-13, UPC-A, Code 128, Code 93):
        // emit instantaneously on frame 1 only for crystal-clear Tier 1 E2E decodes;
        // curved, glare-affected, or Tier 2 recovered decodes require 2 agreeing frames (~33 ms).
        if outcome.tier == DecodeTier::Tier1E2e && outcome.decode.confidence >= 0.88 {
            1
        } else {
            self.config.tier2_low_conf_min_frames.max(2)
        }
    }
}

fn record_vote(
    votes: &mut Vec<VoteEntry>,
    symbology: Symbology,
    payload: &str,
    now_ms: u64,
    window_ms: u64,
) -> u8 {
    votes.retain(|v| now_ms.saturating_sub(v.last_ms) <= window_ms);
    if let Some(entry) = votes
        .iter_mut()
        .find(|v| v.symbology == symbology && v.payload == payload)
    {
        entry.count = entry.count.saturating_add(1);
        entry.last_ms = now_ms;
        entry.count
    } else {
        votes.push(VoteEntry {
            symbology,
            payload: payload.to_string(),
            count: 1,
            last_ms: now_ms,
        });
        1
    }
}

/// Resample a 1D waveform to exact `target_len` using linear interpolation.
fn resample_1d(sig: &[f32], target_len: usize) -> Vec<f32> {
    if sig.len() == target_len {
        return sig.to_vec();
    }
    if sig.is_empty() {
        return vec![0.5; target_len];
    }
    let scale = (sig.len() - 1) as f32 / (target_len - 1).max(1) as f32;
    (0..target_len)
        .map(|i| sample_1d_linear(sig, i as f32 * scale))
        .collect()
}

/// Sub-pixel align a ring buffer of 1D waveforms to the highest-weight reference frame
/// and fuse them using inverse-glare/sharpness weighted trimmed averaging.
fn stack_aligned_waveforms(history: &[StoredWaveform]) -> Vec<f32> {
    let n = history[0].samples.len();
    let best_idx = history
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.weight.total_cmp(&b.1.weight))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let ref_sig = &history[best_idx].samples;

    let mut aligned: Vec<(Vec<f32>, f32)> = Vec::with_capacity(history.len());
    let max_lag = 16isize;

    for (idx, item) in history.iter().enumerate() {
        if idx == best_idx {
            aligned.push((item.samples.clone(), item.weight));
        } else {
            let lag = estimate_subpixel_lag(ref_sig, &item.samples, max_lag, 0.97);
            let mut shifted = vec![0.0f32; n];
            shift_line_linear(&item.samples, &mut shifted, lag);
            aligned.push((shifted, item.weight));
        }
    }

    let mut stacked = vec![0.0f32; n];
    for i in 0..n {
        // Weighted average, down-weighting saturated glare peaks (> 0.96) when darker values exist
        let mut w_sum = 0.0f32;
        let mut v_sum = 0.0f32;
        let has_non_glare = aligned.iter().any(|(s, _)| s[i] < 0.96);

        for (sig, base_w) in &aligned {
            let v = sig[i];
            let w = if has_non_glare && v >= 0.96 {
                base_w * 0.05
            } else {
                *base_w
            };
            v_sum += v * w;
            w_sum += w;
        }
        stacked[i] = if w_sum > 1e-6 { v_sum / w_sum } else { ref_sig[i] };
    }

    normalize_rolling_envelope(&stacked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scanbro_symbologies::encode_symbology;

    fn render_1d(bits: &[u8], px_per_mod: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(bits.len() * px_per_mod);
        for &b in bits {
            out.extend(core::iter::repeat_n(if b == 1 { 0.0 } else { 1.0 }, px_per_mod));
        }
        out
    }

    #[test]
    fn weak_symbology_requires_two_frame_consensus() {
        let mut engine = TemporalFusionEngine::new(FusionConfig::default());
        let obb = Obb {
            cx: 200.0,
            cy: 100.0,
            width: 180.0,
            height: 50.0,
            angle: 0.0,
            coherence: 0.9,
            gradient_energy: 400.0,
        };
        let (tid, _, _) = engine.associate_obb(obb, 100);
        let outcome = Stage4Outcome {
            decode: RawDecode {
                payload: "123456".to_string(),
                raw_bytes: b"123456".to_vec(),
                symbology: Symbology::Itf,
                confidence: 0.95,
                gs1_elements: Vec::new(),
                start_pos: 10.0,
                end_pos: 190.0,
                module_width_samples: 3.0,
            },
            tier: DecodeTier::Tier1E2e,
            polarity: Polarity::Normal,
        };
        // Frame 1: suppressed pending multi-frame consensus!
        assert!(engine.submit_decode(tid, outcome.clone(), 100, false).is_none());
        // Frame 2: identical decode confirmed!
        let verified = engine.submit_decode(tid, outcome, 133, false).unwrap();
        assert_eq!(verified.frames_fused, 2);
        assert_eq!(verified.outcome.decode.payload, "123456");
    }

    #[test]
    fn temporal_half_stitch_recovers_shifting_glare_across_two_frames() {
        let bits = encode_symbology(Symbology::Ean13, "4006381333931").unwrap();
        let clean = render_1d(&bits, 4);
        let mid = clean.len() / 2;

        // Frame 1: blinding whiteout glare completely wipes out the RIGHT half
        let mut frame1 = clean.clone();
        for v in &mut frame1[(mid + 12)..] {
            *v = 1.0;
        }
        // Frame 2: blinding whiteout glare completely wipes out the LEFT half
        let mut frame2 = clean.clone();
        for v in &mut frame2[..(mid - 12)] {
            *v = 1.0;
        }

        let mut engine = TemporalFusionEngine::new(FusionConfig::default());
        let obb = Obb {
            cx: 200.0,
            cy: 120.0,
            width: 300.0,
            height: 60.0,
            angle: 0.0,
            coherence: 0.85,
            gradient_energy: 300.0,
        };
        let opts = DecoderOptions::default();

        let (tid1, _, _) = engine.associate_obb(obb, 100);
        assert!(engine
            .fuse_and_recover(tid1, &frame1, 0.35, 0.6, Polarity::Normal, &opts, 100)
            .is_none());

        let (tid2, _, _) = engine.associate_obb(obb, 133);
        assert_eq!(tid1, tid2);
        let recovered = engine
            .fuse_and_recover(tid2, &frame2, 0.35, 0.6, Polarity::Normal, &opts, 133)
            .expect("Temporal fusion must stitch left half from frame 1 + right half from frame 2");
        assert_eq!(recovered.outcome.decode.payload, "4006381333931");
        assert_eq!(recovered.outcome.tier, DecodeTier::TemporalFused);
    }
}
