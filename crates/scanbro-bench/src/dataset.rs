//! Real public dataset evaluation loader and runner for `scanbro-bench`.
//!
//! Supports:
//! - ZXing-C++ test corpus (`ean13-*`, `upca-*`, `code128-*`, `code39-*`, `itf-*`, `codabar-*`, `none-*`)
//! - WWU Muenster Barcode Database (paired `.txt`, ground-truth index, or filename-embedded EAN/UPC)
//! - ArTe-Lab 1D Medium & Rotated datasets (paired `.txt` / `GroundTruth` folder)
//! - Generic CSV/TSV manifests (`image_path,expected_payload[,symbology]`) for InventBar/ParcelBar/custom kits

use image::GenericImageView;
use scanbro_core::{BroEngine, DecodeResult, ImageView};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A single labelled real-world image sample.
#[derive(Debug, Clone)]
pub struct DatasetSample {
    /// Logical group/folder name (e.g. `"ean13-1"`, `"none-1"`, `"wwu"`).
    pub group: String,
    pub image_path: PathBuf,
    /// Expected barcode payload(s). Empty means negative image (expect 0 decodes!).
    pub expected: Vec<String>,
    /// True if this is an explicit negative/false-positive sample.
    pub is_negative: bool,
}

/// Owned decoded real image ready to wrap in `ImageView`.
pub struct LoadedImage {
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
    pub rgb: Vec<u8>,
}

impl LoadedImage {
    pub fn view(&self) -> ImageView<'_> {
        ImageView::from_luma(&self.luma, self.width, self.height)
            .with_rgb(&self.rgb, self.width as usize * 3)
    }
}

/// Load a real image file (PNG, JPEG, WebP, GIF, BMP, PNM) into native Y luma + packed RGB.
/// If `max_dim > 0` and either image edge exceeds `max_dim`, downscales cleanly preserving aspect ratio.
pub fn load_real_image(path: &Path, max_dim: u32) -> Result<LoadedImage, String> {
    let mut img = image::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
    let (w, h) = img.dimensions();
    if max_dim > 0 && (w > max_dim || h > max_dim) {
        img = img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle);
    }
    let rgb_img = img.to_rgb8();
    let width = rgb_img.width();
    let height = rgb_img.height();
    let rgb = rgb_img.into_raw();

    // Compute BT.601 luma plane matching smartphone YUV Y-plane
    let mut luma = Vec::with_capacity((width * height) as usize);
    for px in rgb.chunks_exact(3) {
        let y = (77u32 * px[0] as u32 + 150u32 * px[1] as u32 + 29u32 * px[2] as u32) >> 8;
        luma.push(y as u8);
    }

    Ok(LoadedImage {
        width,
        height,
        luma,
        rgb,
    })
}

/// Discover labelled samples recursively inside a dataset directory (auto-detecting ZXing, WWU, ArTe-Lab).
pub fn discover_dataset_dir(root: &Path) -> Result<Vec<DatasetSample>, String> {
    if !root.exists() {
        return Err(format!("Dataset path does not exist: {}", root.display()));
    }

    // Check if an explicit index file exists at root (e.g. `ground_truth.txt` / `labels.csv`)
    for index_name in &["manifest.csv", "labels.csv", "ground_truth.txt", "gt.txt"] {
        let idx_path = root.join(index_name);
        if idx_path.is_file() {
            return load_manifest(&idx_path);
        }
    }

    let mut samples = Vec::new();
    collect_dir_recursive(root, root, &mut samples)?;
    samples.sort_by(|a, b| a.group.cmp(&b.group).then_with(|| a.image_path.cmp(&b.image_path)));
    Ok(samples)
}

/// Load samples from a CSV or TSV manifest (`path,expected_payload[,symbology]`).
/// Empty `expected_payload` marks a negative image expecting 0 decodes.
pub fn load_manifest(manifest_path: &Path) -> Result<Vec<DatasetSample>, String> {
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let content = fs::read_to_string(manifest_path)
        .map_err(|e| format!("Failed to read manifest {}: {e}", manifest_path.display()))?;

    let mut samples = Vec::new();
    for (line_no, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Skip header row if present
        if line_no == 0 && (line.to_ascii_lowercase().starts_with("path,") || line.to_ascii_lowercase().starts_with("image,")) {
            continue;
        }
        let sep = if line.contains('\t') { '\t' } else { ',' };
        let parts: Vec<&str> = line.split(sep).map(|s| s.trim().trim_matches('"')).collect();
        if parts.is_empty() || parts[0].is_empty() {
            continue;
        }
        let img_rel = Path::new(parts[0]);
        let image_path = if img_rel.is_absolute() {
            img_rel.to_path_buf()
        } else {
            base_dir.join(img_rel)
        };
        let expected_str = parts.get(1).copied().unwrap_or("");
        let group = parts
            .get(2)
            .filter(|s| !s.is_empty())
            .map(|s| (*s).to_string())
            .unwrap_or_else(|| {
                image_path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "manifest".to_string())
            });

        let is_negative = expected_str.is_empty() || expected_str.eq_ignore_ascii_case("NONE");
        let expected = if is_negative {
            Vec::new()
        } else {
            expected_str
                .split('|')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };

        samples.push(DatasetSample {
            group,
            image_path,
            expected,
            is_negative,
        });
    }
    Ok(samples)
}

fn collect_dir_recursive(
    root: &Path,
    dir: &Path,
    out: &mut Vec<DatasetSample>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|x| x.path()))
        .collect();
    paths.sort();

    for path in paths {
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name.eq_ignore_ascii_case("groundtruth") {
                continue;
            }
            collect_dir_recursive(root, &path, out)?;
        } else if is_supported_image(&path) {
            let rel_parent = path
                .parent()
                .and_then(|p| p.strip_prefix(root).ok())
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    root.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "dataset".to_string())
                });

            let group_lower = rel_parent.to_ascii_lowercase();
            let is_neg_folder = group_lower.starts_with("none")
                || group_lower.contains("falsepositive")
                || group_lower.contains("negative");

            if is_neg_folder {
                out.push(DatasetSample {
                    group: rel_parent,
                    image_path: path,
                    expected: Vec::new(),
                    is_negative: true,
                });
                continue;
            }

            // Look for paired `.txt` ground-truth file (ZXing / ArTe-Lab / WWU convention)
            if let Some(gt) = find_paired_ground_truth(&path) {
                if !gt.is_empty() {
                    out.push(DatasetSample {
                        group: rel_parent,
                        image_path: path,
                        expected: gt,
                        is_negative: false,
                    });
                    continue;
                }
            }

            // WWU Muenster filename fallback: e.g. `05102009081-4006381333931.jpg`
            if let Some(code) = extract_ean_from_filename(&path) {
                out.push(DatasetSample {
                    group: rel_parent,
                    image_path: path,
                    expected: vec![code],
                    is_negative: false,
                });
            }
        }
    }
    Ok(())
}

fn is_supported_image(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "pgm" | "ppm" | "pnm"
    )
}

fn find_paired_ground_truth(img_path: &Path) -> Option<Vec<String>> {
    let stem = img_path.file_stem()?.to_string_lossy();
    let parent = img_path.parent()?;

    // Build candidate GT paths:
    // 1. Exact stem: `<stem>.txt`, `<stem>.result.txt`, `GroundTruth/<stem>.txt`
    // 2. Prefix-shared ZXing convention: e.g. `989-a.webp` or `036-2!.webp` -> `989.txt` / `036.txt`
    let mut candidates = vec![
        parent.join(format!("{stem}.txt")),
        parent.join(format!("{stem}.result.txt")),
        parent.join("GroundTruth").join(format!("{stem}.txt")),
    ];
    if let Some(gp) = parent.parent() {
        candidates.push(gp.join("GroundTruth").join(format!("{stem}.txt")));
    }
    if let Some((prefix, _)) = stem.split_once('-') {
        if !prefix.is_empty() {
            candidates.push(parent.join(format!("{prefix}.txt")));
        }
    }

    for cand in &candidates {
        if cand.is_file() {
            if let Ok(bytes) = fs::read(cand) {
                let text = String::from_utf8_lossy(&bytes);
                // Preserve intentional leading/trailing spaces (e.g., Code 39 payloads),
                // only stripping line endings `\r` / `\n`.
                let lines: Vec<String> = text
                    .lines()
                    .map(|l| l.trim_end_matches('\r').to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                if !lines.is_empty() {
                    return Some(lines);
                }
            }
        }
    }
    None
}

/// Extract a valid 13-digit EAN-13 or 8-digit EAN-8 embedded in a WWU-style filename.
fn extract_ean_from_filename(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    for token in stem.split(|c: char| !c.is_ascii_digit()) {
        if token.len() == 13 || token.len() == 8 {
            let digits: Vec<u8> = token.bytes().map(|b| b - b'0').collect();
            if scanbro_symbologies::ean_upc::verify_ean_upc_checksum(&digits) {
                return Some(token.to_string());
            }
        }
    }
    None
}

/// Check if a decoded payload matches an expected ground-truth payload under standard 1D equivalence
/// (exact match, UPC-A 12-digit ↔ EAN-13 leading-zero equivalence, or Codabar optional A/B/C/D guards).
pub fn payload_matches(expected: &str, got: &str) -> bool {
    if expected == got {
        return true;
    }
    // UPC-A (12 digits) <-> EAN-13 (`0` + 12 digits)
    if expected.len() == 12 && got.len() == 13 && got.starts_with('0') && &got[1..] == expected {
        return true;
    }
    if got.len() == 12 && expected.len() == 13 && expected.starts_with('0') && &expected[1..] == got
    {
        return true;
    }
    // UPC-E (8 digits) <-> expanded UPC-A (12 digits) or EAN-13 (`0` + 12 digits)
    if got.len() == 8 && got.bytes().all(|b| b.is_ascii_digit()) {
        let mut arr = [0u8; 8];
        for (i, b) in got.bytes().enumerate() {
            arr[i] = b - b'0';
        }
        if arr[0] <= 1 {
            let expanded = scanbro_symbologies::ean_upc::expand_upce_to_upca(&arr);
            let upca: String = expanded.iter().map(|&d| (b'0' + d) as char).collect();
            let ean13 = format!("0{upca}");
            if expected == upca || expected == ean13 {
                return true;
            }
        }
    }
    // Codabar: some corpora strip start/stop A/B/C/D while ScanBro keeps them
    if got.len() >= 3
        && matches!(got.as_bytes()[0], b'A'..=b'D')
        && matches!(got.as_bytes()[got.len() - 1], b'A'..=b'D')
        && &got[1..got.len() - 1] == expected
    {
        return true;
    }
    // Ignore GS1 ASCII GS (0x1D) control separator differences when corpus omits FNC1
    let exp_clean: String = expected.chars().filter(|&c| c != '\x1D').collect();
    let got_clean: String = got.chars().filter(|&c| c != '\x1D').collect();
    !exp_clean.is_empty() && exp_clean == got_clean
}

#[derive(Default)]
struct GroupReport {
    total: usize,
    decoded_correct: usize,
    misreads: usize,
    false_positives: usize,
    load_errors: usize,
    latencies_us: Vec<u64>,
    tiers: BTreeMap<&'static str, usize>,
    is_negative: bool,
}

impl GroupReport {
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

/// Summary returned by `run_real_dataset_eval`.
#[allow(dead_code)]
pub struct DatasetEvalSummary {
    pub positive_total: usize,
    pub positive_correct: usize,
    pub positive_misreads: usize,
    pub negative_total: usize,
    pub negative_fps: usize,
}

/// Execute `BroEngine::decode_still_image` across every discovered real-world dataset sample
/// and print a detailed per-group benchmark report (plus optional JSON summary).
pub fn run_real_dataset_eval(
    engine: &mut BroEngine,
    samples: &[DatasetSample],
    max_dim: u32,
    verbose: bool,
    json_out: Option<&Path>,
) -> Result<DatasetEvalSummary, String> {
    let mut groups: BTreeMap<String, GroupReport> = BTreeMap::new();
    let mut all_tiers: BTreeMap<&'static str, usize> = BTreeMap::new();

    for sample in samples {
        let rep = groups.entry(sample.group.clone()).or_default();
        rep.is_negative = sample.is_negative;

        let loaded = match load_real_image(&sample.image_path, max_dim) {
            Ok(img) => img,
            Err(err) => {
                rep.load_errors += 1;
                if verbose {
                    eprintln!("  [LOAD ERR] {err}");
                }
                continue;
            }
        };

        let view = loaded.view();
        let t0 = Instant::now();
        let results: Vec<DecodeResult> = engine.decode_still_image(&view);
        let us = t0.elapsed().as_micros() as u64;

        rep.total += 1;
        rep.latencies_us.push(us);

        if sample.is_negative {
            if !results.is_empty() {
                rep.false_positives += 1;
                if verbose {
                    println!(
                        "  [FP] {} -> {:?} \"{}\" ({:?})",
                        sample.image_path.display(),
                        results[0].symbology,
                        results[0].payload,
                        results[0].tier
                    );
                }
            }
            continue;
        }

        // Positive sample: check if ANY expected payload was decoded cleanly
        let matched = results.iter().find(|r| {
            sample
                .expected
                .iter()
                .any(|exp| payload_matches(exp, &r.payload))
        });

        if let Some(hit) = matched {
            rep.decoded_correct += 1;
            *rep.tiers.entry(hit.tier.label()).or_insert(0) += 1;
            *all_tiers.entry(hit.tier.label()).or_insert(0) += 1;
        } else if let Some(wrong) = results.first() {
            rep.misreads += 1;
            if verbose {
                println!(
                    "  [MISREAD] {} | expected={:?} got={:?} \"{}\" ({:?})",
                    sample.image_path.display(),
                    sample.expected,
                    wrong.symbology,
                    wrong.payload,
                    wrong.tier
                );
            }
        } else if verbose {
            println!(
                "  [MISS] {} ({}x{}) | expected={:?}",
                sample.image_path.display(),
                loaded.width,
                loaded.height,
                sample.expected
            );
        }
    }

    println!(
        "\n{:<28} | {:>9} | {:>6} | {:>7} | {:>6} | {:>8} | {:>8}",
        "Dataset Group", "Decoded", "Rate", "Misread", "FP", "p50 (ms)", "p95 (ms)"
    );
    println!("{}", "-".repeat(90));

    let mut pos_total = 0usize;
    let mut pos_correct = 0usize;
    let mut pos_misreads = 0usize;
    let mut neg_total = 0usize;
    let mut neg_fps = 0usize;

    let mut json_groups = Vec::new();

    for (name, rep) in &mut groups {
        let p50 = rep.p50_ms();
        let p95 = rep.p95_ms();

        if rep.is_negative {
            neg_total += rep.total;
            neg_fps += rep.false_positives;
            let pass_rate = if rep.total > 0 {
                100.0 * (rep.total - rep.false_positives) as f64 / rep.total as f64
            } else {
                100.0
            };
            println!(
                "{:<28} | {:>4}/{:<4} | {:>5.1}% | {:>7} | {:>6} | {:>8.2} | {:>8.2}",
                format!("{name} (neg)"),
                rep.total - rep.false_positives,
                rep.total,
                pass_rate,
                0,
                rep.false_positives,
                p50,
                p95
            );
        } else {
            pos_total += rep.total;
            pos_correct += rep.decoded_correct;
            pos_misreads += rep.misreads;
            let rate = if rep.total > 0 {
                100.0 * rep.decoded_correct as f64 / rep.total as f64
            } else {
                0.0
            };
            println!(
                "{:<28} | {:>4}/{:<4} | {:>5.1}% | {:>7} | {:>6} | {:>8.2} | {:>8.2}",
                name, rep.decoded_correct, rep.total, rate, rep.misreads, 0, p50, p95
            );
        }

        json_groups.push(format!(
            "    {{\"group\":\"{}\",\"is_negative\":{},\"total\":{},\"decoded\":{},\"misreads\":{},\"false_positives\":{},\"p50_ms\":{:.2},\"p95_ms\":{:.2}}}",
            name.replace('"', "\\\""),
            rep.is_negative,
            rep.total,
            rep.decoded_correct,
            rep.misreads,
            rep.false_positives,
            p50,
            p95
        ));
    }

    println!("{}", "-".repeat(90));
    let overall_rate = if pos_total > 0 {
        100.0 * pos_correct as f64 / pos_total as f64
    } else {
        0.0
    };
    println!(
        "{:<28} | {:>4}/{:<4} | {:>5.1}% | {:>7} | {:>6} |",
        "OVERALL REAL DATASET", pos_correct, pos_total, overall_rate, pos_misreads, neg_fps
    );
    if neg_total > 0 {
        println!(
            "Negative / Non-Barcode Real Images: {} / {} false positives",
            neg_fps, neg_total
        );
    }

    println!("\nPer-Tier Recovery Breakdown:");
    for (tier, count) in &all_tiers {
        println!("  - {:<18}: {} decodes", tier, count);
    }

    if let Some(out_path) = json_out {
        let json = format!(
            "{{\n  \"positive_total\": {},\n  \"positive_correct\": {},\n  \"positive_rate_pct\": {:.2},\n  \"positive_misreads\": {},\n  \"negative_total\": {},\n  \"negative_false_positives\": {},\n  \"groups\": [\n{}\n  ]\n}}\n",
            pos_total,
            pos_correct,
            overall_rate,
            pos_misreads,
            neg_total,
            neg_fps,
            json_groups.join(",\n")
        );
        fs::write(out_path, json)
            .map_err(|e| format!("Failed to write JSON report {}: {e}", out_path.display()))?;
        println!("\nWrote JSON benchmark report to {}", out_path.display());
    }

    Ok(DatasetEvalSummary {
        positive_total: pos_total,
        positive_correct: pos_correct,
        positive_misreads: pos_misreads,
        negative_total: neg_total,
        negative_fps: neg_fps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_equivalence_rules() {
        assert!(payload_matches("0012345000065", "01234565")); // UPC-E -> EAN-13
        assert!(payload_matches("012345000065", "01234565"));  // UPC-E -> UPC-A
        assert!(payload_matches("036000291452", "0036000291452")); // UPC-A <-> EAN-13
        assert!(payload_matches("12345", "A12345B")); // Codabar guard stripping
        assert!(!payload_matches("4006381333931", "4006381333932"));
    }

    #[test]
    fn wwu_filename_ean_extraction() {
        let p = Path::new("05102009081-4006381333931.jpg");
        assert_eq!(extract_ean_from_filename(p).as_deref(), Some("4006381333931"));
        let bad = Path::new("photo_1234567890123.jpg"); // invalid check digit
        assert_eq!(extract_ean_from_filename(bad), None);
    }
}
