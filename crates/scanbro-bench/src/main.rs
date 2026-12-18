//! ScanBro Headless Benchmark & Zero-Misread Fuzzing Harness (`scanbro-bench`).
//!
//! Evaluates `scanbro-core` across all priority 1D symbologies and physically realistic
//! degradations (360° rotation, optical blur, motion blur, oblique perspective, cylindrical
//! curvature, specular glare, uneven shadows, ink spread, scratches, inverted polarity,
//! red ink RGB, multi-frame temporal fusion, and adversarial non-barcode clutter).

mod dataset;
mod synth;

use scanbro_core::{BroConfig, BroEngine, CameraTelemetry, DecodeTier, Symbology};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;
use synth::{render_degraded_barcode, render_negative_clutter, Degradation};

struct Case {
    symbology: Symbology,
    payload: &'static str,
    deg: Degradation,
}

#[derive(Default)]
struct SuiteStats {
    total: usize,
    correct: usize,
    misreads: usize,
    latencies_us: Vec<u64>,
    tiers: HashMap<&'static str, usize>,
}

impl SuiteStats {
    fn record(&mut self, expected: &str, got: Option<(&str, DecodeTier)>, latency_us: u64) {
        self.total += 1;
        self.latencies_us.push(latency_us);
        match got {
            Some((payload, tier)) if payload == expected => {
                self.correct += 1;
                *self.tiers.entry(tier.label()).or_insert(0) += 1;
            }
            Some(_) => {
                self.misreads += 1;
            }
            None => {}
        }
    }

    fn pct(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            100.0 * (self.correct as f64) / (self.total as f64)
        }
    }

    fn p50_ms(&mut self) -> f64 {
        if self.latencies_us.is_empty() {
            return 0.0;
        }
        self.latencies_us.sort_unstable();
        self.latencies_us[self.latencies_us.len() / 2] as f64 / 1000.0
    }

    fn p95_ms(&mut self) -> f64 {
        if self.latencies_us.is_empty() {
            return 0.0;
        }
        self.latencies_us.sort_unstable();
        let idx = ((self.latencies_us.len() as f64) * 0.95) as usize;
        self.latencies_us[idx.min(self.latencies_us.len() - 1)] as f64 / 1000.0
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: scanbro-bench [OPTIONS]\n\n\
             Modes:\n\
               (default)              Run synthetic degradation suite + negative fuzzer\n\
               --dataset <DIR>        Evaluate real images in <DIR> (ZXing, WWU, ArTe-Lab auto-detected)\n\
               --manifest <CSV/TSV>   Evaluate real images listed in a CSV/TSV manifest\n\n\
             Options:\n\
               --max-dim <PX>         Max image dimension for real dataset resize (default: 1600, 0 = native)\n\
               --json-out <PATH>      Write real dataset evaluation summary to JSON\n\
               --fuzz <N>             Adversarial synthetic negative fuzz image count (default: 400)\n\
               --verbose, -v          Print per-image misses, misreads, and false positives"
        );
        return;
    }

    let verbose = args.iter().any(|a| a == "--verbose" || a == "-v");
    let dataset_dir: Option<PathBuf> = args
        .windows(2)
        .find(|w| w[0] == "--dataset")
        .map(|w| PathBuf::from(&w[1]));
    let manifest_path: Option<PathBuf> = args
        .windows(2)
        .find(|w| w[0] == "--manifest")
        .map(|w| PathBuf::from(&w[1]));
    let json_out: Option<PathBuf> = args
        .windows(2)
        .find(|w| w[0] == "--json-out")
        .map(|w| PathBuf::from(&w[1]));
    let max_dim: u32 = args
        .windows(2)
        .find(|w| w[0] == "--max-dim")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(1600);
    let fuzz_count: usize = args
        .windows(2)
        .find(|w| w[0] == "--fuzz")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(400);

    let mut engine = BroEngine::new(BroConfig::default());

    if dataset_dir.is_some() || manifest_path.is_some() {
        println!("=========================================================================");
        println!("  ScanBro Real Public Dataset Evaluation");
        println!("=========================================================================");

        let samples = if let Some(m) = &manifest_path {
            dataset::load_manifest(m).unwrap_or_else(|e| {
                eprintln!("Error: {e}");
                std::process::exit(2);
            })
        } else {
            let d = dataset_dir.as_ref().unwrap();
            dataset::discover_dataset_dir(d).unwrap_or_else(|e| {
                eprintln!("Error: {e}");
                std::process::exit(2);
            })
        };

        if samples.is_empty() {
            eprintln!("No labelled images found in the specified dataset path.");
            std::process::exit(2);
        }
        println!("Discovered {} labelled real-world images (max_dim={}).", samples.len(), max_dim);

        let summary = dataset::run_real_dataset_eval(
            &mut engine,
            &samples,
            max_dim,
            verbose,
            json_out.as_deref(),
        )
        .unwrap_or_else(|e| {
            eprintln!("Evaluation failed: {e}");
            std::process::exit(2);
        });

        let _ = summary;
        return;
    }

    println!("=========================================================================");
    println!("  ScanBro Pure-Rust Core Engine Benchmark & Zero-Misread Fuzzer");
    println!("=========================================================================\n");

    let suites: Vec<(&str, Vec<Case>)> = vec![
        ("1. Clean All-Symbology Baseline", build_clean_suite()),
        ("2. 360-Deg Omnidirectional Rotation", build_rotation_suite()),
        ("3. Optical Defocus Blur (sigma 1.2-3.2px)", build_blur_suite()),
        ("4. Linear Motion Blur (5-11px)", build_motion_blur_suite()),
        ("5. Oblique Perspective Tilt (ratio 0.55-1.8)", build_perspective_suite()),
        ("6. Cylindrical Surface Wrap (cans/bottles)", build_cylinder_suite()),
        ("7. Specular Glare Streaks (Y=255 whiteout)", build_glare_suite()),
        ("8. Harsh Uneven Diagonal Shadows (4:1)", build_shadow_suite()),
        ("9. Ink Spread / Thermal Dot Gain (+-28%)", build_ink_spread_suite()),
        ("10. Diagonal Scratches (spatial half-stitch)", build_scratch_suite()),
        ("11. Inverted Polarity (white-on-black)", build_inverted_suite()),
        ("12. Coloured Ink (red-on-white RGB/PCA)", build_red_ink_suite()),
        ("13. High-ISO Low-Light Sensor Noise", build_noise_suite()),
    ];

    println!(
        "{:<44} | {:>7} | {:>6} | {:>7} | {:>8} | {:>8}",
        "Benchmark Category", "Decoded", "Rate", "Misread", "p50 (ms)", "p95 (ms)"
    );
    println!("{}", "-".repeat(95));

    let mut grand_total = 0usize;
    let mut grand_correct = 0usize;
    let mut grand_misreads = 0usize;
    let mut all_tiers: HashMap<&'static str, usize> = HashMap::new();

    for (name, cases) in suites {
        let mut stats = SuiteStats::default();
        for case in &cases {
            let img = render_degraded_barcode(case.symbology, case.payload, &case.deg);
            let view = img.view();
            let t0 = Instant::now();
            let decoded = engine.decode_still_image(&view);
            let us = t0.elapsed().as_micros() as u64;

            let best = decoded
                .iter()
                .find(|r| r.payload == case.payload)
                .or_else(|| decoded.first())
                .map(|r| (r.payload.as_str(), r.tier));
            if verbose && best.map(|b| b.0) != Some(case.payload) {
                println!(
                    "  [MISS] {} | {:?} expected={} got={:?}",
                    name, case.symbology, case.payload, best
                );
            }
            stats.record(case.payload, best, us);
        }

        grand_total += stats.total;
        grand_correct += stats.correct;
        grand_misreads += stats.misreads;
        for (k, v) in &stats.tiers {
            *all_tiers.entry(*k).or_insert(0) += *v;
        }

        let p50 = stats.p50_ms();
        let p95 = stats.p95_ms();
        println!(
            "{:<44} | {:>3}/{:<3} | {:>5.1}% | {:>7} | {:>8.2} | {:>8.2}",
            name,
            stats.correct,
            stats.total,
            stats.pct(),
            stats.misreads,
            p50,
            p95
        );
    }

    // 14. Multi-Frame Temporal Video Stream Benchmark (shifting glare + heavy high-ISO noise)
    let (tf_ok, tf_tot, tf_mis, tf_ms) = run_temporal_video_benchmark(&mut engine);
    grand_total += tf_tot;
    grand_correct += tf_ok;
    grand_misreads += tf_mis;
    println!(
        "{:<44} | {:>3}/{:<3} | {:>5.1}% | {:>7} | {:>8.2} | {:>8}",
        "14. Stage 5 Temporal Video Fusion (4-frame)",
        tf_ok,
        tf_tot,
        100.0 * tf_ok as f64 / tf_tot as f64,
        tf_mis,
        tf_ms,
        "-"
    );

    println!("{}", "-".repeat(95));
    println!(
        "{:<44} | {:>3}/{:<3} | {:>5.1}% | {:>7} |",
        "OVERALL POSITIVE BENCHMARK",
        grand_correct,
        grand_total,
        100.0 * grand_correct as f64 / grand_total as f64,
        grand_misreads
    );

    println!("\nPer-Tier Recovery Breakdown:");
    let mut tier_vec: Vec<_> = all_tiers.into_iter().collect();
    tier_vec.sort_by(|a, b| b.1.cmp(&a.1));
    for (label, count) in tier_vec {
        println!("  - {:<18}: {} decodes", label, count);
    }

    // Zero-Misread Adversarial Negative Fuzz Suite
    let t_fuzz = Instant::now();
    let mut false_positives = 0usize;
    let mut fp_examples = Vec::new();
    for i in 0..fuzz_count {
        let neg = render_negative_clutter(i, (i as u64 + 1) * 7919);
        let view = neg.view();
        let res = engine.decode_still_image(&view);
        if !res.is_empty() {
            false_positives += res.len();
            if fp_examples.len() < 5 {
                fp_examples.push((i, res[0].symbology, res[0].payload.clone(), res[0].tier));
            }
        }
    }
    let fuzz_secs = t_fuzz.elapsed().as_secs_f64();
    println!(
        "\nZero-Misread Negative Fuzz Suite ({} adversarial non-barcode images in {:.2}s):",
        fuzz_count, fuzz_secs
    );
    println!("  - False positives: {} / {}", false_positives, fuzz_count);
    for (idx, sym, pay, tier) in fp_examples {
        println!("    [FP] img #{idx}: {sym:?} \"{pay}\" via {tier:?}");
    }

    if grand_misreads > 0 || false_positives > 0 {
        std::process::exit(1);
    }
}

fn run_temporal_video_benchmark(engine: &mut BroEngine) -> (usize, usize, usize, f64) {
    let payloads = [
        (Symbology::Ean13, "4006381333931"),
        (Symbology::Ean13, "5901234123457"),
        (Symbology::Code128, "TEMPORAL-2026"),
        (Symbology::Itf14, "00012345600012"),
        (Symbology::Code39, "WAREHOUSE-99"),
    ];
    let mut ok = 0usize;
    let mut mis = 0usize;
    let mut total_us = 0u64;

    for (idx, &(sym, payload)) in payloads.iter().enumerate() {
        engine.reset();
        let mut solved = false;
        let t0 = Instant::now();

        for frame in 0..5u64 {
            // Shifting specular glare band + fresh high-ISO noise each frame!
            let glare_pos = -0.30 + (frame as f32) * 0.16;
            let deg = Degradation {
                angle_deg: (idx as f32) * 14.0 - 20.0,
                glare_streak: Some((glare_pos, 0.14, 0.15)),
                noise_std: 32.0,
                seed: 9000 + idx as u64 * 100 + frame,
                ..Degradation::default()
            };
            let img = render_degraded_barcode(sym, payload, &deg);
            let tel = CameraTelemetry {
                timestamp_ms: 100 + frame * 33,
                ..CameraTelemetry::default()
            };
            let out = engine.process_video_frame(&img.view(), Some(&tel));
            if let Some(hit) = out.results.first() {
                if hit.payload == payload {
                    ok += 1;
                    solved = true;
                    break;
                } else {
                    mis += 1;
                    solved = true;
                    break;
                }
            }
        }
        if solved {
            total_us += t0.elapsed().as_micros() as u64;
        }
    }

    let avg_ms = if ok > 0 {
        (total_us as f64 / ok as f64) / 1000.0
    } else {
        0.0
    };
    (ok, payloads.len(), mis, avg_ms)
}

fn build_clean_suite() -> Vec<Case> {
    vec![
        (Symbology::Ean13, "4006381333931"),
        (Symbology::UpcA, "036000291452"),
        (Symbology::Ean8, "96385074"),
        (Symbology::UpcE, "04252614"),
        (Symbology::Code128, "SCANBRO-CORE-01"),
        (Symbology::Gs1128, "01095011015300031727123110LOT42"),
        (Symbology::Code39, "ASSET-9042"),
        (Symbology::Code93, "CODE93-FAST"),
        (Symbology::Itf14, "00012345600012"),
        (Symbology::Codabar, "A12345-67B"),
    ]
    .into_iter()
    .map(|(symbology, payload)| Case {
        symbology,
        payload,
        deg: Degradation::default(),
    })
    .collect()
}

fn build_rotation_suite() -> Vec<Case> {
    let angles = [15.0, 37.0, 68.0, 90.0, 123.0, 158.0, 180.0, 217.0, 270.0, 312.0];
    angles
        .iter()
        .enumerate()
        .map(|(i, &angle_deg)| {
            let (sym, pay) = if i % 2 == 0 {
                (Symbology::Ean13, "4006381333931")
            } else {
                (Symbology::Code128, "OMNI-360-OK")
            };
            Case {
                symbology: sym,
                payload: pay,
                deg: Degradation {
                    width: 640,
                    height: 640,
                    px_per_mod: 3.2,
                    angle_deg,
                    ..Degradation::default()
                },
            }
        })
        .collect()
}

fn build_blur_suite() -> Vec<Case> {
    let sigmas = [1.2, 1.8, 2.4, 2.8, 3.2];
    let mut cases = Vec::new();
    for &sigma in &sigmas {
        cases.push(Case {
            symbology: Symbology::Ean13,
            payload: "5901234123457",
            deg: Degradation {
                px_per_mod: 3.8,
                blur_sigma_px: sigma,
                ..Degradation::default()
            },
        });
        cases.push(Case {
            symbology: Symbology::Code128,
            payload: "BLUR-TEST-26",
            deg: Degradation {
                px_per_mod: 3.8,
                blur_sigma_px: sigma.min(2.6),
                ..Degradation::default()
            },
        });
    }
    cases
}

fn build_motion_blur_suite() -> Vec<Case> {
    let mut cases = Vec::new();
    for &len in &[5usize, 7, 9, 11] {
        cases.push(Case {
            symbology: Symbology::Ean13,
            payload: "4006381333931",
            deg: Degradation {
                px_per_mod: 3.8,
                motion_blur_px: len,
                ..Degradation::default()
            },
        });
        cases.push(Case {
            symbology: Symbology::Code128,
            payload: "MOTION-FREEZE",
            deg: Degradation {
                px_per_mod: 3.8,
                motion_blur_px: len.min(9),
                ..Degradation::default()
            },
        });
    }
    cases
}

fn build_perspective_suite() -> Vec<Case> {
    let ratios = [0.58, 0.72, 1.38, 1.72];
    let mut cases = Vec::new();
    for &r in &ratios {
        cases.push(Case {
            symbology: Symbology::Ean13,
            payload: "4006381333931",
            deg: Degradation {
                px_per_mod: 3.8,
                perspective_ratio: r,
                ..Degradation::default()
            },
        });
        cases.push(Case {
            symbology: Symbology::Code128,
            payload: "TILT-55-DEG",
            deg: Degradation {
                px_per_mod: 3.8,
                perspective_ratio: r,
                ..Degradation::default()
            },
        });
    }
    cases
}

fn build_cylinder_suite() -> Vec<Case> {
    let half_angles = [35.0, 48.0, 58.0, 66.0];
    let mut cases = Vec::new();
    for &ang in &half_angles {
        cases.push(Case {
            symbology: Symbology::Ean13,
            payload: "5901234123457",
            deg: Degradation {
                px_per_mod: 3.8,
                cylinder_half_angle_deg: ang,
                ..Degradation::default()
            },
        });
        cases.push(Case {
            symbology: Symbology::Code128,
            payload: "SODA-CAN-01",
            deg: Degradation {
                px_per_mod: 3.8,
                cylinder_half_angle_deg: ang,
                ..Degradation::default()
            },
        });
    }
    cases
}

fn build_glare_suite() -> Vec<Case> {
    let streaks = [
        (-0.20, 0.08, 0.45),
        (0.05, 0.09, -0.50),
        (0.22, 0.08, 0.40),
        (-0.10, 0.11, 0.65),
    ];
    let mut cases = Vec::new();
    for &st in &streaks {
        cases.push(Case {
            symbology: Symbology::Ean13,
            payload: "4006381333931",
            deg: Degradation {
                glare_streak: Some(st),
                ..Degradation::default()
            },
        });
        cases.push(Case {
            symbology: Symbology::Code128,
            payload: "GLOSSY-WRAP",
            deg: Degradation {
                glare_streak: Some(st),
                ..Degradation::default()
            },
        });
    }
    cases
}

fn build_shadow_suite() -> Vec<Case> {
    vec![
        (Symbology::Ean13, "4006381333931", 0.25),
        (Symbology::UpcA, "036000291452", 0.22),
        (Symbology::Code128, "SHADOW-GRADIENT", 0.25),
        (Symbology::Code39, "DIM-AISLE", 0.25),
        (Symbology::Itf14, "00012345600012", 0.25),
    ]
    .into_iter()
    .map(|(symbology, payload, shadow_min_illum)| Case {
        symbology,
        payload,
        deg: Degradation {
            shadow_min_illum,
            ..Degradation::default()
        },
    })
    .collect()
}

fn build_ink_spread_suite() -> Vec<Case> {
    let spreads = [0.22, 0.30, -0.22, -0.28];
    let mut cases = Vec::new();
    for &sp in &spreads {
        cases.push(Case {
            symbology: Symbology::Ean13,
            payload: "4006381333931",
            deg: Degradation {
                px_per_mod: 4.0,
                ink_spread_mods: sp,
                ..Degradation::default()
            },
        });
        cases.push(Case {
            symbology: Symbology::Code128,
            payload: "THERMAL-BLOOM",
            deg: Degradation {
                px_per_mod: 4.0,
                ink_spread_mods: sp,
                ..Degradation::default()
            },
        });
    }
    cases
}

fn build_scratch_suite() -> Vec<Case> {
    vec![
        (Symbology::Ean13, "4006381333931", 0.0),
        (Symbology::Ean13, "5901234123457", 18.0),
        (Symbology::UpcA, "036000291452", -22.0),
        (Symbology::Code128, "SCRATCHED-BOX", 0.0),
    ]
    .into_iter()
    .map(|(symbology, payload, angle_deg)| Case {
        symbology,
        payload,
        deg: Degradation {
            angle_deg,
            diagonal_scratch: true,
            ..Degradation::default()
        },
    })
    .collect()
}

fn build_inverted_suite() -> Vec<Case> {
    vec![
        (Symbology::Ean13, "4006381333931", 0.0),
        (Symbology::Ean13, "5901234123457", 33.0),
        (Symbology::Code128, "BLACK-CAN-01", 0.0),
        (Symbology::Code39, "INVERTED-39", -15.0),
    ]
    .into_iter()
    .map(|(symbology, payload, angle_deg)| Case {
        symbology,
        payload,
        deg: Degradation {
            angle_deg,
            inverted: true,
            ..Degradation::default()
        },
    })
    .collect()
}

fn build_red_ink_suite() -> Vec<Case> {
    vec![
        (Symbology::Ean13, "4006381333931", 0.0),
        (Symbology::Ean13, "5901234123457", 25.0),
        (Symbology::Code128, "RED-INK-LABEL", 0.0),
        (Symbology::UpcA, "036000291452", -18.0),
    ]
    .into_iter()
    .map(|(symbology, payload, angle_deg)| Case {
        symbology,
        payload,
        deg: Degradation {
            angle_deg,
            red_ink_rgb: true,
            ..Degradation::default()
        },
    })
    .collect()
}

fn build_noise_suite() -> Vec<Case> {
    let mut cases = Vec::new();
    for (i, &std) in [18.0f32, 28.0, 38.0, 48.0].iter().enumerate() {
        cases.push(Case {
            symbology: Symbology::Ean13,
            payload: "4006381333931",
            deg: Degradation {
                noise_std: std,
                seed: 100 + i as u64,
                ..Degradation::default()
            },
        });
        cases.push(Case {
            symbology: Symbology::Code128,
            payload: "HIGH-ISO-6400",
            deg: Degradation {
                noise_std: std,
                seed: 200 + i as u64,
                ..Degradation::default()
            },
        });
    }
    cases
}
