# ScanBro

Free, open-source, 100% offline, camera-only mobile 1D barcode scanner engineered around a zero-dependency pure-Rust computational imaging & soft-decision decoding engine (`scanbro-core`).

See [PRD_SCANBRO.md](PRD_SCANBRO.md) for the complete product and technical specification.

## Architecture

- **`crates/scanbro-types`** — Geometry (`Obb`, `Point2`), zero-copy `ImageView`, symbology enums, `CameraTelemetry`, bidirectional `CameraDirective`, `QualityGrade`, and `XRayDiagnostics`.
- **`crates/scanbro-symbologies`** — Ground-truth tables, encoders, checksums, and offline GS1-128 AI parser for EAN-13, EAN-8, UPC-A, UPC-E, Code 128, GS1-128, Code 39, Code 93, ITF / ITF-14, and Codabar.
- **`crates/scanbro-locate`** — Stage 2A 360° Structure Tensor & gradient anisotropy OBB localizer with directional gap bridging, collinear fragment merging, and RGB chroma-gradient fallback.
- **`crates/scanbro-signal`** — Stage 3 oriented multi-scanline bilinear sampling, sub-pixel scanline cross-correlation alignment, specular glare & scratch masking, trimmed-mean stacking, rolling local envelope normalization, auto-inverted polarity, 1D projective cross-ratio rectification, cylindrical inverse-arcsine unwrapping, RGB/PCA contrast projection, and bar-uniformity consistency gating.
- **`crates/scanbro-decode`** — Stage 4 adaptive cascade:
  - **Tier 1:** Prominence-gated sub-pixel edge extractor + ink-spread-invariant Edge-to-Similar-Edge (E2E) deterministic decoders.
  - **Tier 2:** 1D FFT regularized Wiener & Richardson-Lucy deconvolution, projective/cylindrical geometric unwrapping, blurred deformable-template exact Viterbi decoding (bypassing hard binarization), spatial EAN/UPC half-code stitching, and ISO/IEC 15416-inspired quality grading.
- **`crates/scanbro-fuse`** — Stage 5 multi-frame OBB tracking, rolling aligned 1D waveform super-resolution stacking, soft LLR accumulation, temporal half-code stitching, strict zero-misread weak-symbology consensus, and the unified `CameraPolicyController` (`CameraDirective`).
- **`crates/scanbro-core`** — Top-level `BroEngine` (real-time video stream + Photo/Gallery Rescue mode) and `ScanBuffer` (default one-scan-per-line monospace textarea workspace with per-scan Undo/Redo, single-operation undoable Clear, one-tap Copy formatting, Smart Hold-Deduplication, and CSV/JSON export).
- **`crates/scanbro-ffi`** — Zero-copy C-ABI bridge (`include/scanbro.h`) shared by the thin native mobile shells.
- **`crates/scanbro-bench`** — Deterministic synthetic barcode renderer, physical degradation suite, temporal video bench, and adversarial zero-misread fuzzer.
- **`apps/ios` & `apps/android`** — Thin native SwiftUI (`AVFoundation`) and Jetpack Compose (`Camera2`, zero `INTERNET` permission) mobile shells.

## Build, Test & Benchmark

```bash
# Run all unit tests across the Rust workspace
cargo test --workspace

# Run the full release synthetic degradation benchmark & adversarial negative fuzzer
cargo run --release -p scanbro-bench -- --fuzz 500

# Fetch the open-source zxing-cpp 1D + negative real-photo corpus (Apache-2.0)
python3 scripts/fetch_datasets.py --zxing

# Evaluate ScanBro on real public datasets (auto-detects ZXing, WWU Muenster, ArTe-Lab)
cargo run --release -p scanbro-bench -- --dataset datasets/zxing --json-out datasets/zxing_report.json

# Or evaluate any custom dataset / InventBar / ParcelBar via CSV/TSV manifest
cargo run --release -p scanbro-bench -- --manifest datasets/custom/manifest.csv

# Build Android APK (requires Android SDK/NDK, Gradle, and cargo-ndk)
bash scripts/build_android.sh debug

# Build iOS XCFramework + Xcode App (requires macOS, Xcode, and xcodegen)
bash scripts/build_ios.sh
```

## Latest Real Public Dataset Benchmark (`zxing-cpp` 1D + Negative Corpus, 267 real images)

Includes all 54 `!`-marked hard torture-test shots in `zxing-cpp`'s corpus:

| Dataset Group | Decoded | Rate | Misreads | False Positives | p50 Latency |
| :--- | :---: | :---: | :---: | :---: | :---: |
| `ean13-1` | 18/18 | 100.0% | 0 | 0 | 9.03 ms |
| `ean13-2` (multi-angle/glare/blur) | 31/40 | 77.5% | 0 | 0 | 85.69 ms |
| `ean8-1` | 7/8 | 87.5% | 0 | 0 | 2.85 ms |
| `upca-1` | 6/6 | 100.0% | 0 | 0 | 1.72 ms |
| `upca-2` (multi-angle/glare/blur) | 51/63 | 81.0% | 0 | 0 | 8.72 ms |
| `upce-1` | 3/3 | 100.0% | 0 | 0 | 0.68 ms |
| `upce-2` | 12/26 | 46.2% | 0 | 0 | 72.17 ms |
| `code128-1` (incl. FNC4 Latin-1) | 2/2 | 100.0% | 0 | 0 | 238.26 ms |
| `code128-2` | 15/15 | 100.0% | 0 | 0 | 12.35 ms |
| `code39-1` / `code39-2` | 8/9 | 88.9% | 0 | 0 | 61–75 ms |
| `code93-1` | 2/2 | 100.0% | 0 | 0 | 4.29 ms |
| `itf-1` / `itf-2` | 14/15 | 93.3% | 0 | 0 | 1.1–59 ms |
| `codabar-1` / `codabar-2` | 13/14 | 92.9% | 0 | 0 | 2.3–2.7 ms |
| `none-1` + `none-2` (negative real scenes) | 46/46 | 100.0% | 0 | **0 / 46** | — |
| **Overall Real Positive Corpus** | **182/221** | **82.4%** | **0** | **0** | — |

## Latest Synthetic Degradation Benchmark (`scanbro-bench --release --fuzz 500`)

| Category | Decoded | Rate | Misreads | p50 Latency |
| :--- | :---: | :---: | :---: | :---: |
| Clean All-Symbology Baseline (10 symbologies) | 10/10 | 100.0% | 0 | 3.74 ms |
| 360° Omnidirectional Rotation | 10/10 | 100.0% | 0 | 5.32 ms |
| Optical Defocus Blur ($\sigma = 1.2\text{–}3.2\text{ px}$) | 10/10 | 100.0% | 0 | 5.45 ms |
| Linear Motion Blur ($5\text{–}11\text{ px}$) | 7/8 | 87.5% | 0 | 13.40 ms |
| Oblique Perspective Tilt (ratio $0.55\text{–}1.8$) | 8/8 | 100.0% | 0 | 4.50 ms |
| Cylindrical Surface Wrap (cans/bottles) | 8/8 | 100.0% | 0 | 4.45 ms |
| Specular Glare Streaks ($Y = 255$ whiteout) | 8/8 | 100.0% | 0 | 4.20 ms |
| Harsh Uneven Diagonal Shadows (4:1 gradient) | 5/5 | 100.0% | 0 | 3.93 ms |
| Ink Spread / Thermal Dot Gain ($\pm 28\%$) | 8/8 | 100.0% | 0 | 3.73 ms |
| Diagonal Scratches (spatial half-stitch) | 4/4 | 100.0% | 0 | 4.18 ms |
| Inverted Polarity (white-on-black) | 4/4 | 100.0% | 0 | 3.83 ms |
| Coloured Ink (red-on-white RGB/PCA) | 4/4 | 100.0% | 0 | 3.88 ms |
| High-ISO Low-Light Sensor Noise | 8/8 | 100.0% | 0 | 5.42 ms |
| Stage 5 Temporal Video Fusion (4-frame shifting glare) | 5/5 | 100.0% | 0 | — |
| **Overall Positive Benchmark** | **99/100** | **99.0%** | **0** | — |
| **Adversarial Non-Barcode Negative Fuzzing** | **0 / 500 FP** | — | **0** | — |

## Licence

Dual-licensed under MIT or Apache-2.0.
