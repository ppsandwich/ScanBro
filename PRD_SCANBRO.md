# ScanBro: Product Requirements Document

**Status:** Confirmed Scope v1.2 — Research-backed product and technical specification  
**Date:** 18 December 2026  
**Product Name:** ScanBro  
**Category:** Free & Open-Source Mobile Utility / Computer-Vision Barcode Scanner (Simultaneous iOS & Android, Pure-Rust Core Engine)

---

## 1. Product Summary & Core Thesis

**ScanBro** is a free, open-source, strictly offline, camera-only mobile barcode scanning app engineered to be the fastest, most accurate, and most resilient reader for **linear (1D) barcodes** on consumer smartphones.

While QR codes and 2D matrix codes have benefited from built-in finder patterns, Reed-Solomon error correction, and years of mobile OS optimisation, **1D linear barcodes** (EAN-13, UPC-A/E, Code 128, GS1-128, Code 39, ITF-14, Codabar, GS1 DataBar) remain notoriously frustrating to scan with a phone camera. Everyday users and workers routinely fight apps that stall unless a barcode is held perfectly horizontal, dead-centre, flat, evenly lit, glare-free, and tack-sharp.

ScanBro solves this by treating mobile 1D scanning as an **end-to-end computational imaging and noisy-channel communications problem**, rather than a naive frame-by-frame black-and-white thresholding task. By combining:

1. **Machine-vision camera control** (shutter-over-ISO motion freeze, macro lens orchestration, active focus sweeps, anti-glare exposure bracketing, and smart chroma channel selection),
2. **360° omnidirectional oriented localization** (pure-Rust classical structure-tensor & gradient anisotropy first; quantized NPU OBB only if empirical benchmarks prove it necessary),
3. **Sub-pixel geometric rectification and multi-scanline waveform stacking** (including perspective cross-ratio correction, cylindrical unwrapping, and specular-glare masking),
4. **Soft-decision probabilistic decoding** (bypassing premature binarization via Edge-to-Similar-Edge invariance, deformable templates, blur-aware Viterbi/HMM inference, and 1D deconvolution), and
5. **Multi-frame temporal fusion with strict zero-misread guardrails** (combining partial and noisy reads across consecutive frames while eliminating substitution errors),

ScanBro aims to deliver enterprise-grade 1D scanning performance (rivalling commercial SDKs like Scandit, Dynamsoft, and Cognex) inside a fast, zero-bloat, **100% offline, free and open-source** utility built on a shared **Rust core engine** (`scanbro-core`).

### 1.1 Confirmed Product Decisions
- **Packaging & Monetisation:** Completely **free and open-source** utility. No ads, no subscriptions, no Pro paywalls, and no telemetry. `scanbro-core` is also cleanly structured as an open-source Rust workspace.
- **Platform Sequencing:** **Simultaneous iOS and Android launch**, sharing `scanbro-core` from day one via UniFFI bindings paired with thin native SwiftUI (`AVFoundation`) and Jetpack Compose (`Camera2`) camera shells.
- **Pure-Rust First (Benchmark-Gated NPU Scope):** First build and empirically benchmark how far **pure-Rust classical CV + soft-decision Viterbi/deformable templates + geometric unwrapping + multi-frame temporal fusion** can push 1D accuracy and speed. On-device NPU/ML models (Tier 2B OBB / Tier 3 1D SR / HRI OCR) are strictly deferred behind a Phase 3 benchmark gate and only added if measurable real-world gaps remain.
- **Online Lookup Providers:** **None.** ScanBro includes zero built-in product, ISBN, or web lookup integrations and requires zero network permissions. It focuses purely on fast, accurate scanning, structured local parsing (e.g., GS1 AIs), history, copying, sharing, and local export.
- **Default Capture Interface:** Launch directly into a live viewfinder paired with a **large monospace textarea** that appends verified barcode values automatically, **one scan per line**, accompanied by dedicated **Undo** and **Redo** buttons (removing and restoring one scan per press) and a one-tap **Copy to Clipboard** action.

---

## 2. Research Findings: Why Existing 1D Camera Scanners Fail

Extensive review of academic literature (Gallo & Manduchi, Wachenfeld et al., Sörös, Zamberletti, Creusot & Munawar, and 2023–2026 mobile NPU OBB/super-resolution papers), open-source decoders (`zxing-cpp`, `ZBar`), mobile SDKs (Google ML Kit, Apple Vision), and commercial engines (Scandit, Dynamsoft, Cognex, barKoder) highlights **seven root causes** behind slow, picky 1D camera scanning:

### 2.1 The Seven Failure Modes

| # | Failure Mode | What Goes Wrong in Typical Apps | Real-World Trigger |
| :--- | :--- | :--- | :--- |
| 1 | **Premature Hard Binarization** | Converting grayscale pixels to binary (`0`/`1`) before decoding destroys continuous edge gradients. Once blurred or unevenly lit bars merge into one black blob, no downstream decoder can recover them. | Out-of-focus close-ups, motion blur, dim stockrooms, faded thermal receipts |
| 2 | **Axis-Aligned Single-Line Sampling** | Sampling only horizontal (or 90°-rotated) pixel rows misses tilted codes and causes single scratches, specular streaks, or creases to break the entire scanline. | Angled handheld scanning, scratched packaging, price stickers overlapping bars |
| 3 | **Photography-Oriented Camera Defaults** | Default OS camera pipelines favour low ISO and slow shutter speeds (introducing motion smear), meter exposure across the whole frame (blowing out glossy white labels), and let autofocus hunt endlessly on backgrounds. | Moving hands in dim aisles, glossy plastic wrap under LED store lights, close-up small barcodes |
| 4 | **Geometric & Surface Distortion** | Tilting a barcode introduces projective compression (far end narrows non-linearly). Curved surfaces (cans, bottles, pill vials, cables) warp module widths sinusoidally and push outer bars out of the lens depth of field. | Drink cans, condiment bottles, angled parcel boxes, curved pouches |
| 5 | **No Temporal Memory** | Treating each 30–60 fps video frame as an isolated still image discards 95%+ of captured signal. Glare, handshake, and sensor noise vary frame-to-frame, yet naive scanners start from scratch every 16 ms. | Handheld jitter, shifting glare across glossy cellophane, distant low-res barcodes |
| 6 | **Ink Spread, Colour & Polarity Blindness** | Flexographic/thermal dot gain thickens bars and shrinks spaces. Standard luma-only processing loses contrast on coloured inks (especially red bars on white) and fails on inverted (white-on-black) packaging. | Cheap thermal shipping labels, red/orange retail barcodes, matte-black craft cans |
| 7 | **Misread vs. Sensitivity Trade-Off** | Unlike 2D codes with Reed-Solomon ECC, 1D codes have weak or absent checksums (EAN/UPC: 1 mod-10 digit; Code 39 & ITF: often none). Aggressive heuristics produce silent substitution errors or "stitched" phantom reads. | Partial scans of ITF-14 cartons, noisy Code 39 asset tags, adjacent multi-barcode labels |

### 2.2 Competitive & Engine Landscape

| Engine / App Class | Architecture | Strengths | Key Weaknesses on 1D Barcodes |
| :--- | :--- | :--- | :--- |
| **ZBar** (legacy C) | Differential edge scanlines, heuristic thresholds | Very fast on clean, horizontal retail UPC/EAN | Collapses under rotation, blur, glare, perspective skew, or curvature; effectively unmaintained |
| **ZXing-C++** (modern C++17/20) | Multi-row sampling, adaptive binarization, E2E distance (`PatternView`) | Clean open-source baseline, active maintenance, solid fast-path accuracy | Still struggles with severe blur, heavy perspective/curvature, extreme glare, and multi-frame recovery |
| **Apple Vision / Google ML Kit** | OS-integrated CV + closed neural localizers | Strong baseline on mainstream consumer devices; easy integration | Black-box tuning; limited camera-control synergy; uneven performance across extreme glare, curved surfaces, macro focus hunting, and low-contrast/inverted 1D edge cases |
| **Scandit / Dynamsoft / Cognex** | Proprietary camera control + adaptive CV + neural localization/deblur + multi-frame logic | Industry benchmark for blurry, damaged, glossy, and curved 1D scanning | Expensive enterprise B2B licensing; closed SDKs unavailable as a fast, zero-bloat consumer/prosumer utility |
| **ScanBro (Target)** | **Pure-Rust SIMD DSP/CV core + native camera control + soft probabilistic decoding + temporal fusion (+ benchmark-gated NPU rescue)** | **Free & open-source; purpose-built for extreme 1D resilience, 360° speed, zero-misread integrity, zero-network privacy, and transparent diagnostics** | Higher initial R&D complexity in signal processing and device-specific camera tuning |

---

## 3. Goals, Non-Goals & Success Metrics

### 3.1 Product Goals
1. **Unmatched 1D Resilience:** Reliably decode 1D barcodes across severe tilt/rotation, uneven shadows, glossy glare, low light, moderate defocus/motion blur, curved cans/bottles, ink bleed, coloured inks, and partial scratches.
2. **Instant Perceived Speed:** Feel instantaneous on normal codes — launch straight to viewfinder and lock onto clear barcodes faster than the user finishes aiming.
3. **Zero Silent Misreads:** Never sacrifice data integrity for speed. Aggressive recovery tiers must be backed by strict mathematical verification and temporal consensus.
4. **Zero-Friction Ergonomics:** Eliminate rigid alignment boxes. Users should point casually from any angle, one-handed, without fiddling with zoom or flashlight toggles.
5. **Offline & Private by Default:** 100% on-device processing. No camera frames leave the device, no mandatory account, no cloud decoding latency.

### 3.2 Non-Goals
- Any monetisation, ads, subscriptions, paid Pro tiers, or closed-source commercial SDK lock-in.
- Any online product lookups, ISBN/price APIs, cloud decoding, telemetry, or network permissions.
- Shipping heavy ML/NPU models prematurely before measuring the full ceiling of pure-Rust classical CV, soft-decision Viterbi decoding, and multi-frame temporal fusion.
- Competing as a full enterprise MDM or warehouse ERP platform.
- Treating 2D barcodes (QR, Data Matrix, Aztec) as the primary R&D focus — they are supported cleanly as convenience companions, not the differentiator.

### 3.3 Quantitative Success Metrics (Target Benchmarks)

| Metric | Target (MVP / Phase 2) | Target (Full Resilience / Phase 3) | Measurement Method |
| :--- | :--- | :--- | :--- |
| **Cold-Start to First Analysed Frame** | ≤ 600 ms | ≤ 450 ms | Mid-tier iOS & Android profiling |
| **Median Time-to-Decode (Standard 1D)** | ≤ 120 ms (from code entering FOV) | ≤ 80 ms | Automated video-stream benchmark |
| **Median Time-to-Decode (Challenging 1D: glare, 45° tilt, low light, curved)** | ≤ 450 ms | ≤ 300 ms | Physical torture-test kit (50 real items) |
| **Decode Rate — Clean/Standard Public Sets** (WWU Muenster, ArTe-Lab) | ≥ 97.5% | ≥ 99.0% | Offline automated regression suite |
| **Decode Rate — Degraded Synthetic Suite** (blur, glare, 55° perspective, cylinder, low light, scratch) | ≥ 80% | ≥ 92% | ScanBro synthetic degradation benchmark |
| **False-Positive / Misread Rate (Checked Symbologies: EAN/UPC/Code 128)** | < 1 in 100,000 scans | < 1 in 500,000 scans | Fuzzing + non-barcode clutter + degraded video corpus |
| **False-Positive / Misread Rate (Unchecked Symbologies: Code 39, ITF)** | < 1 in 50,000 scans | < 1 in 200,000 scans | Multi-frame consensus + quiet-zone/length verification |
| **Sustained Frame Pipeline Budget** | ≥ 30 fps (≤ 33 ms/frame) | 60 fps fast path (≤ 16 ms), ≥ 25 fps rescue path | Thermal-sustained 5-minute continuous scan test |

---

## 4. Target Users & Primary Journeys

### 4.1 Target Personas
1. **Everyday Consumer / Shopper:** Scanning groceries, pantry items, ISBNs, receipts, or loyalty cards in dim kitchens, bright supermarket glare, or curved cans without wanting to fight the camera.
2. **Retail, Logistics & Inventory Worker:** Rapidly scanning dozens of shipping labels (Code 128, ITF-14, GS1-128), faded thermal stickers, shrink-wrapped pallets, or cramped shelves in batch mode.
3. **Collector / Archivist / Librarian:** Cataloguing books (ISBN/EAN-13 + 5-digit add-ons), vinyl, games, or equipment asset tags (Code 39, Codabar) — often worn, yellowed, or printed on glossy sleeves.
4. **Power User / QA / Print Tester:** Checking why a physical barcode fails on legacy scanners using ScanBro's live **X-Ray Diagnostic Mode** (ISO/IEC 15416-inspired quality grade, blur/glare telemetry, raw GS1 byte inspection).

### 4.2 Core User Journeys
- **Journey 1 — Casual Instant Scan & Copy:** User opens ScanBro → split live viewfinder and large scan textarea appear immediately → casually waves phone over a glossy, tilted soft-drink can → AR polygon snaps cleanly onto the curved barcode → haptic click + subtle chime within ~150 ms → the decoded barcode value appears immediately on its own line in the textarea → user taps **Copy** to put it on the clipboard (or keeps scanning more items right away without dismissing any popups).
- **Journey 2 — Continuous Multi-Item Capture with Instant Undo/Redo:** User sweeps across 30 warehouse boxes, books, or pantry items → each verified barcode appends automatically on a new line in the large textarea while smart hold-deduplication prevents accidental repeats → user accidentally catches an unwanted adjacent label → taps **Undo** once to remove that exact scan (or **Redo** if they change their mind) → taps **Copy** to paste the whole newline-delimited list into a spreadsheet, notes app, or inventory form.
- **Journey 3 — Crowded Multi-Barcode Selection:** User aims at a parcel shipping label containing four stacked 1D barcodes → switches to **Shelf/Target Mode** → all four barcodes are simultaneously outlined with live decoded previews → user taps the specific tracking barcode (or aligns the optional precision crosshair) to append only that barcode as the next line in the textarea.
- **Journey 4 — Rescue a Damaged Photo:** User imports a blurry or glare-spotted photo of a torn receipt barcode from their photo gallery → ScanBro runs its full offline multi-tier pure-Rust rescue pipeline (multi-scale search + geometric unwrap + 1D deconvolution + soft Viterbi + half-code stitching) and appends the recovered value cleanly into the textarea.

---

## 5. The Resilient 1D Scanning Engine ("BroEngine") — Technical Architecture

ScanBro's defining advantage is an **Adaptive Multi-Stage Cascade** built in Rust (`scanbro-core`). Simple, clean barcodes exit through a sub-10 ms fast path; degraded, angled, glossy, or blurred barcodes automatically escalate through progressively deeper computational recovery stages without slowing down normal scans.

```mermaid
flowchart TD
    A["Stage 1: Smart Machine-Vision Camera<br/>AVFoundation / Camera2<br/>Shutter-first AE, Macro Switch, Focus Sweep, Smart Torch"] --> B["Zero-Copy YUV Luma Frame<br/>(+ On-Demand RGB Chroma / PCA)"]
    B --> C["Stage 2A: Fast Localization (&lt;4 ms)<br/>Structure Tensor &amp; Gradient Anisotropy<br/>360° Orientation + Candidate OBBs"]
    C -- "No candidate or<br/>low confidence<br/>(Phase 3B Gate)" --> D["Stage 2B (Conditional NPU Fallback):<br/>Quantized INT8 OBB Detector<br/>(Only if Pure-Rust Ceiling Falls Short)"]
    C -- "OBB Found" --> E["Stage 3: Geometric Rectification &amp; Signal Extraction<br/>Oriented Multi-Scanline Bilinear Sampling"]
    D -- "OBB Found" --> E
    E --> E1["Sub-Pixel Scanline Alignment +<br/>Glare/Scratch Masking + Trimmed-Mean Stacking"]
    E1 --> E2["Projective Cross-Ratio &amp; Cylindrical Unwrap +<br/>Rolling Envelope Norm + Auto-Inverted Polarity"]
    E2 --> F["Stage 4 — Tier 1 (&lt;2 ms):<br/>Sub-Pixel Edge-to-Similar-Edge (E2E) Decoder"]
    F -- "Valid Decode" --> I["Stage 5: Temporal Multi-Frame Fusion &amp;<br/>Zero-Misread Consensus Engine"]
    F -- "Failed" --> G["Stage 4 — Tier 2 (4–12 ms):<br/>Soft-Decision Probabilistic Decoder<br/>Deformable Templates + Blur PSF + Viterbi/HMM +<br/>1D Deconvolution + Half-Code Stitching"]
    G -- "Valid Decode" --> I
    G -- "Failed &amp; Stuck &gt;150 ms<br/>(Phase 3B Gate)" --> H["Stage 4 — Tier 3 (Conditional NPU):<br/>Tiny 1D Neural SR/Deblur Restorer<br/>(+ Optional HRI OCR Prior)<br/>Re-validated by Deterministic Grammar"]
    H --> I
    I -- "Single-Frame Insufficient<br/>(Noise / Glare / Weak Symbology)" --> I2["Accumulate Aligned 1D Waveforms /<br/>Soft LLRs / Partial Halves Across Frames"]
    I2 --> A
    I -- "Checksum + Consensus Verified" --> J["Emit Verified Scan Event<br/>Payload + Symbology + Polygon + Quality Telemetry"]
```

---

### 5.1 Stage 1: Smart Machine-Vision Camera Acquisition

Most scanning failures happen **before a single pixel reaches the decoder**. ScanBro bypasses generic camera wrappers and talks directly to **iOS `AVFoundation`** and **Android `Camera2`** to enforce a machine-vision capture policy:

1. **Motion-Freeze Exposure Policy (Shutter over ISO):**
   - Hand tremor and product movement blur narrow bars irreversibly. In low light, default camera AE drops shutter speed to `1/15s–1/30s`, smearing 1D edges.
   - ScanBro clamps maximum exposure duration aggressively (target `≤ 1/250s`, escalating up to `1/125s` only in near-darkness) and lets sensor ISO gain rise instead. High-ISO luminance noise is zero-mean and easily eliminated by ScanBro's multi-scanline and multi-frame stacking; motion blur is not.
2. **Targeted ROI Metering & Anti-Glare Exposure Bracketing:**
   - Once a candidate barcode OBB is tracked, dynamically move hardware AF and AE metering regions (`focusPointOfInterest` / `exposurePointOfInterest` on iOS; `CONTROL_AF_REGIONS` / `CONTROL_AE_REGIONS` on Android) directly onto the barcode rather than metering the whole frame.
   - **Specular Clipping Detector:** If > 8% of pixels inside the barcode ROI saturate near ceiling (`Y > 245`), drop exposure target bias (`-0.7` to `-1.5` EV) or cycle a 2-frame alternating exposure bracket (normal EV / `-1.5` EV). Because specular hotspots shrink sharply at lower exposure, multi-frame fusion recovers obscured bars effortlessly.
3. **Intelligent Macro Lens & Active Focus Sweep:**
   - Detect physical camera capabilities at startup (`LENS_INFO_MINIMUM_FOCUS_DISTANCE` on Android; `builtInUltraWideCamera` + `minimumFocusDistance` on iOS).
   - Automatically switch to the macro-capable physical lens when the user brings a tiny or dense barcode (e.g., high-density Code 128 on electronics or small EAN-8) closer than the primary wide lens's minimum focus distance.
   - **Anti-Hunt Focus Sweep:** If Stage 2 localises a barcode-shaped anisotropic region whose edge sharpness (high-frequency gradient energy) stays low for `> 250 ms`, trigger a bounded, throttled one-shot focus sweep (scanning from macro to hyperfocal, with cooldown to protect actuator thermal/battery budget) instead of passively waiting for OS CAF to give up.
4. **Adaptive Smart Torch (Anti-Whiteout Illumination):**
   - Never default to blasting 100% flashlight power, which creates blinding specular reflections on glossy wrappers and foil pouches.
   - Engage automatic torch only when sustained low ambient luminance + clamped shutter/high ISO confirm genuine low light. Start at reduced power (e.g., `0.3–0.5` level on iOS `setTorchModeOn(level:)`; adaptive toggle on Android) and immediately step down or pulse if specular saturation inside the ROI spikes post-activation.
5. **Adaptive Resolution & Nyquist Protection:**
   - Narrowest bar width (the **X-dimension**) must span at least `~1.8–2.5` pixels to avoid catastrophic Nyquist aliasing.
   - Stream `1080p` YUV (`420v` / `YUV_420_888`) by default for 60 fps efficiency, automatically stepping up to a central `4K` / high-res sensor crop (or lossless digital zoom crop) when a distant/small barcode is localised with estimated module width `< 2.0 px`.
6. **Zero-Copy Luma + Adaptive Colour-Channel / PCA Extraction:**
   - Process the native `Y` (luminance) plane directly with zero colour-space conversion overhead on the fast path.
   - If a candidate region exhibits strong chromatic edge energy but weak luminance contrast (e.g., **red/orange/magenta bars on white**, which laser scanners and naive luma pipelines cannot see, or dark bars on a deep red/blue label), extract the ROI from RGB/YUV chroma planes and project along the **maximum-contrast colour axis** (isolating the Green channel for red ink, Red channel for red substrates, or computing a fast 3×3 RGB PCA dominant axis on the ROI).

---

### 5.2 Stage 2: Hybrid 360° Oriented Localization

ScanBro never forces the user to hold a barcode horizontally. Localization runs in a two-tier cascade:

- **Tier 2A — Ultra-Fast Structure Tensor & Gradient Anisotropy (`< 4 ms` on 4× downscaled luma):**
  - Compute horizontal and vertical Sobel gradients ($I_x, I_y$) and accumulate the local 2×2 **Structure Tensor** over strided tile windows:
    $$J = \begin{bmatrix} \sum I_x^2 & \sum I_x I_y \\ \sum I_x I_y & \sum I_y^2 \end{bmatrix}$$
  - Compute local **anisotropy / coherence** $C = \frac{(\lambda_1 - \lambda_2)^2}{(\lambda_1 + \lambda_2)^2 + \epsilon}$ and gradient magnitude. Parallel 1D bars exhibit uniquely strong directional coherence at **any angle $0^\circ\text{–}360^\circ$**, cleanly rejecting isotropic clutter, photographs, and most prose text.
  - Extract exact dominant bar orientation $\theta = \frac{1}{2}\operatorname{atan2}(2 J_{xy}, J_{xx} - J_{yy})$ directly from the tensor eigenvector.
  - Run fast directional morphological closing along $\theta$ and connected-component extraction to yield tight candidate **Oriented Bounding Boxes (OBBs)** $(x, y, w, h, \theta)$.
- **Tier 2B — Lightweight INT8 NPU OBB Detector (`< 8 ms`, Benchmark-Gated Phase 3B Option):**
  - *Not included in MVP.* Built only if Phase 1–3A benchmarks show a meaningful gap in pure-Rust Structure Tensor localization on extreme defocus blur, dense visual clutter, or heavily curved/crumpled packaging.
  - If warranted, runs an ultra-lightweight INT8-quantized single-stage anchor-free OBB network (inspired by *YOLO-Barcode* / *BaFaLo* architectures, ~0.5–1.5M parameters) on Apple Neural Engine (CoreML) / Android NPU/GPU (LiteRT / NNAPI / Vulkan), trained with continuous angular loss (e.g., **Gaussian Wasserstein Distance (GWD)**) to eliminate $-90^\circ/+90^\circ$ angle-wrapping jitter under INT8 quantization.

---

### 5.3 Stage 3: Geometric Rectification & Robust 1D Signal Extraction

Rather than rotating full 2D image patches in memory, ScanBro samples directly along the barcode's native geometry to collapse noisy 2D visual evidence into a pristine 1D reflectance signal:

1. **Oriented Multi-Scanline Bilinear Sampling:**
   - Extract $N = 16\text{ to }48$ parallel scanlines strictly perpendicular to the detected bar orientation $\theta$ across the middle 80% of the OBB height using SIMD bilinear interpolation.
2. **Coherent Sub-Pixel Scanline Stacking (Massive SNR Boost):**
   - Estimate minor residual angle error or bar curvature by computing sub-pixel cross-correlation lag between adjacent scanlines.
   - **Glare, Scratch & Occlusion Masking:** Flag outlier segments per scanline — saturated specular hotspots ($I > 248$), abrupt dark ink blobs/scratches, or sudden local contrast collapse — and assign them near-zero weight.
   - Aggregate aligned scanlines using a **weighted trimmed-mean / Huber-robust estimator** perpendicular to the bars. Even if a diagonal scratch, crease, or glossy streak cuts across every single row at different horizontal offsets, the composite 1D profile emerges completely intact!
3. **Perspective Skew Correction (1D Projective Cross-Ratio Invariance):**
   - At oblique tilt angles (up to $\pm 60^\circ$ yaw/pitch), bar widths compress non-linearly across the scanline.
   - **Boundary Homography (when top/bottom edges are clean):** Fit top and bottom bar-endpoint lines to compute the vanishing point along the scan axis and resample projectively.
   - **Self-Calibrating Cross-Ratio Mapping:** Leverage the **projective cross-ratio invariant** $(A, B; C, D) = \frac{AC \cdot BD}{BC \cdot AD}$ using known fixed-ratio structural elements (e.g., EAN/UPC start, centre, and end guard patterns) to solve the 1D projective transform $x' = \frac{ax + b}{cx + d}$ directly from the scanline without needing full 2D calibration.
4. **Cylindrical / Curved Surface Unwrapping:**
   - Cans, bottles, tubes, and curved pouches compress module widths symmetrically toward the outer edges according to $\Delta x_{\text{img}} \propto \cos(\phi)$ where $\phi$ is the surface wrap angle.
   - Detect curvature automatically via non-uniform local pitch compression toward the OBB ends or parabolic phase shifts across scanlines.
   - Apply a fast 1-parameter **cylindrical inverse-arcsine remap** (grid-searching 3–5 curvature radii $\kappa$ when flat decoding fails) to linearise wrapped bars before decoding.
5. **Illumination Normalisation & Auto-Inverted Polarity (Still Continuous Grayscale!):**
   - Strip shadows, uneven lighting gradients, and ambient colour casts using a **rolling local envelope normaliser** (sliding morphological min/max or 10th/90th percentile envelopes sized to ~2–3× the maximum bar width), mapping the continuous intensity profile cleanly to $[0.0, 1.0]$.
   - Automatically evaluate **inverted polarity** ($1.0 - s[x]$) whenever quiet-zone luminance is lower than internal bar peaks (e.g., white bars printed on black cans or dark boxes).

---

### 5.4 Stage 4: Three-Tier Adaptive Decoding Engine

ScanBro deliberately avoids putting all its eggs in one decoder basket. It cascades from ultra-fast deterministic decoding to deep probabilistic soft-decision decoding, and finally to NPU-assisted restoration:

#### Tier 1: Sub-Pixel Edge-to-Similar-Edge (E2E) Deterministic Decoder (`< 2 ms`)
- **Sub-Pixel Edge Refinement:** Locate bar/space transitions via zero-crossings of the second derivative / quadratic peak interpolation on the first derivative of the continuous 1D waveform (achieving `~0.1 px` edge precision, essential for dense or distant barcodes).
- **Edge-to-Similar-Edge (E2E) Width Measurement:** For multi-width symbologies (Code 128, EAN-13/8, UPC-A/E, GS1 DataBar), decode characters using **similar-edge distances** ($e_1 = b_1 + s_1$, $e_2 = s_1 + b_2$, i.e., rising-to-rising and falling-to-falling edges) rather than raw individual bar/space widths.
  - *Why this is magic:* Uniform **ink spread (dot gain)**, thermal print bloom, and global threshold bias shift leading edges by $+\Delta$ and trailing edges by $-\Delta$. Measuring similar-edge pairs mathematically cancels $\Delta$ to zero!
- Handles ~85% of real-world barcodes in under 2 milliseconds.

#### Tier 2: Soft-Decision Probabilistic & Deformable Template Decoder (`4–12 ms`)
Triggered automatically whenever Tier 1 fails (defocus blur, motion smear, extreme low light, low pixel density, heavy damage). **Hard binarization is completely bypassed.**
- **Online Blur PSF Estimation:** Measure the edge rise-time slope on the quiet-zone-to-start-guard transition to estimate the effective 1D optical blur kernel width $\sigma$.
- **Deformable Templates & Blurred-Signal Likelihoods (Gallo & Manduchi / Wachenfeld approach):**
  - Generate ideal 1D character templates for the candidate symbology, convolve them with the estimated blur kernel $G_\sigma$, and compute continuous normalized cross-correlation / Gaussian log-likelihood scores directly against the grayscale waveform segments.
  - Even when blur completely obliterates narrow 1-module spaces (turning `101` into a shallow grey dip that never crosses a 50% threshold), soft template matching accurately distinguishes subtle valley depths and widths.
- **Viterbi / HMM Global Sequence Decoding:**
  - Model the barcode as a trellis of valid symbol states with exact symbology transition constraints (e.g., EAN-13 L/G/R parity grammar, Code 128 Code Set A/B/C state transitions, exact module counts).
  - Run Viterbi dynamic programming to find the globally maximum-likelihood symbol string, retaining top-$K$ candidate hypotheses and verifying checksums (e.g., EAN mod-10, Code 128 mod-103) to select the exact valid path.
- **Lightweight 1D Regularized Deconvolution:**
  - For severe defocus/motion blur, run a fast 1D Wiener / regularized Richardson-Lucy sharpening pass (only ~512–1024 samples, taking `< 0.5 ms` in SIMD Rust!) constrained to bimodal reflectance bounds before re-running Tier 1/2.
- **Spatial Half-Code & Fragment Stitching (EAN-13 / UPC-A):**
  - When a crease, tear, or glare spot splits an EAN/UPC symbol, independently decode the undamaged left half (anchored between start and centre guards) on one vertical band of scanlines and the right half (centre to end guard) on another band, stitch them via strict scale/geometry compatibility, and validate via EAN-13 left-parity encoding + modulo-10 checksum.

#### Tier 3: On-Device Neural 1D Restoration & Optional HRI OCR Rescue (`< 15 ms`, Benchmark-Gated Phase 3B Option)
*Deferred behind the Phase 3 benchmark gate.* First validate how far pure-Rust Tier 1 + Tier 2 + Multi-Frame Temporal Fusion reaches across both synthetic and physical torture-test benchmarks. Only if measurable recovery headroom remains on severely degraded or torn barcodes, add:
- **Tiny 1D Neural Super-Resolution / Deblurring Network:**
  - Rather than running a heavy 2D image-restoration GAN on full frames (which melts mobile batteries), run a compact 1D U-Net / separable-conv SR network (operating on a `1 × 512` or `8 × 512` rectified strip!) trained on physically realistic synthetic degradations (optical blur, motion smear, sensor noise, glare, sub-Nyquist aliasing, print defects).
  - **Golden Rule — Never Trust Unverified Neural Output:** The restored 1D waveform is **always** passed back into deterministic Tier 1/2 symbology decoders + checksum verification + multi-frame consensus. The neural network sharpens the signal; it is never permitted to freely hallucinate digits.
- **Optional Cross-Modal Human-Readable Interpretation (HRI) OCR Rescue:**
  - Almost every retail and logistics 1D barcode prints its digits right below the bars.
  - When physical bars are genuinely destroyed (torn corner, black marker, deep fold), an opt-in **HRI Rescue** pass crops the text strip immediately beneath the OBB, runs a tiny digits-only CNN/CTC recognizer, and fuses OCR digit posteriors with partial bar decodes under strict checksum validation.
  - Any scan completed via HRI OCR fusion is **explicitly badged in the UI and export metadata** (`source: "ocr_assisted"`) so it can never be mistaken for a pure bar decode.

---

### 5.5 Stage 5: Temporal Multi-Frame Fusion & Zero-Misread Consensus Engine

A camera captures 30–60 observations per second; ScanBro exploits time as a fourth dimension of resolution and accuracy:

1. **Lightweight Multi-Frame OBB Tracking:**
   - Match detected OBBs across consecutive frames using IoU + centroid velocity + orientation similarity (zero heavy optical flow required).
2. **Multi-Frame Temporal Waveform Super-Resolution:**
   - Maintain a rolling ring buffer of the last 8–12 aligned 1D reflectance waveforms for each active tracked barcode.
   - Sub-pixel align each new frame's waveform to the running reference (via phase correlation on guard patterns) and fuse them with inverse-glare / sharpness weighting.
   - *Result:* Micro-handshake shifts sub-pixel sampling phases (beating Nyquist aliasing!), moves specular glare spots off obstructed bars, and averages high-ISO low-light noise by $\sqrt{K}$.
3. **Soft-Decision LLR Accumulation & Temporal Fragment Stitching:**
   - Accumulate per-character log-likelihood ratios (LLRs) across frames for fixed-structure symbologies (EAN/UPC), allowing a barcode that is 70% readable in Frame 1 and 70% readable in Frame 4 to lock cleanly at 99.99% confidence by Frame 5.
   - Stitch a verified left half from Frame $t$ with a verified right half from Frame $t+k$ **only** when both belong to the same continuous tracked OBB trajectory with consistent scale and orientation (preventing cross-barcode stitching!).
4. **Strict Symbology-Aware Misread Prevention:**
   - **Mandatory Checksum Enforcement:** EAN-13/8, UPC-A/E, Code 128, GS1-128, and GS1 DataBar must pass their native check digit/character.
   - **Weak-Symbology Consensus Guardrails:** Symbologies lacking mandatory checksums (**Interleaved 2 of 5 / ITF**, **Code 39**, **Codabar**) are the #1 source of false positives in aggressive scanners:
     - Require **multi-frame temporal consensus** (minimum 2–3 identical independent frame decodes within 500 ms) before emitting.
     - Enforce strict **quiet-zone checks** (`≥ 7–10×` X-dimension or verified bearer bars for ITF) to prevent truncated partial reads.
     - Enforce **minimum length defaults** (e.g., ITF ≥ 6 digits even-length, configurable per profile) and offer optional **Strict Checksum Mode** (Mod-43 for Code 39, Mod-10 for ITF).
   - **Cross-Symbology Sanity Checks:** Reject implausible short/noisy reads inside natural scene textures (e.g., blinds, vents, striped shirts) using bar-height uniformity and quiet-zone flatness checks.

---

### 5.6 Failure-Mode Resilience Matrix

| Challenging Scenario | ScanBro Primary Mitigations | Expected Behaviour |
| :--- | :--- | :--- |
| **Extreme Rotation (0°–360°)** | Structure Tensor dominant orientation $\theta$ + oriented bilinear scanlines | Instant omnidirectional decode; zero alignment friction |
| **Oblique Perspective Tilt (±55°–60°)** | Top/bottom endpoint homography + 1D projective cross-ratio rectification | Decodes tilted boxes/labels on shelves without repositioning |
| **Curved / Cylindrical Surfaces (Cans, Bottles)** | Non-linear pitch detection + cylindrical inverse-arcsine unwrapping + multi-scanline phase alignment | Smoothly reads wrapped beverage cans, vials, and tubes |
| **Glossy Specular Glare / Plastic Wrap** | ROI AE bias drop + 2-step exposure bracketing + per-scanline saturation masking + multi-frame temporal fusion | Reads directly through glare streaks as hand shifts subtly |
| **Defocus & Motion Blur** | Shutter-first AE + active focus sweep + blur-PSF deformable templates + Viterbi soft decoding + 1D deconvolution/SR | Decodes noticeably blurry barcodes where standard apps stall |
| **Low Light / Dim Stockrooms** | High-ISO fast shutter + multi-scanline & multi-frame SNR stacking + adaptive low-glare torch | Clean reads in near-darkness without whiteout glare |
| **Shadows & Uneven Illumination** | Rolling local min/max envelope normalisation (no global Otsu thresholding) | Immune to hard diagonal shadows across the barcode |
| **Ink Spread / Thermal Bloom / Dot Gain** | Sub-pixel Edge-to-Similar-Edge (E2E) width decoding | Cancels uniform bar thickening mathematically |
| **Scratches, Creases, Price Stickers** | Weighted trimmed-mean scanline stacking + EAN/UPC half-code stitching + optional HRI OCR rescue | Bridges diagonal/local damage seamlessly |
| **Coloured Inks (Red on White, Coloured Labels)** | On-demand RGB channel selection (Green channel for red ink) + ROI RGB PCA projection | Reads red/coloured barcodes impossible for laser scanners |
| **Inverted Polarity (White Bars on Black)** | Automatic dual-polarity waveform evaluation | Instant decode on dark packaging without user toggle |
| **Tiny / High-Density Barcodes** | Auto ultra-wide/macro lens switch + 4K/high-res sensor crop + sub-pixel edge refinement | Preserves ≥ 2 px/module on dense serial/electronics labels |

---

## 6. Symbology Support & Accuracy Policy

### 6.1 Tier-1 Priority 1D Symbologies (Full Resilient Engine)

| Symbology | Common Use Cases | Built-in Checksum | Default Consensus Policy | Special Resilience Features |
| :--- | :--- | :--- | :--- | :--- |
| **EAN-13 / EAN-8** | Global retail, ISBN/ISSN | Mandatory Mod-10 + L/G parity | 1 high-conf frame (Tier 1) / 2 frames (Tier 2/3) | Half-code spatial & temporal stitching; 2- & 5-digit add-on support |
| **UPC-A / UPC-E** | North American retail | Mandatory Mod-10 | 1 high-conf frame (Tier 1) / 2 frames (Tier 2/3) | Zero-expansion option; half-code stitching; add-on support |
| **Code 128 / GS1-128** | Shipping, logistics, serials | Mandatory Mod-103 | 1 high-conf frame (Tier 1) / 2 frames (Tier 2/3) | E2E ink-spread invariance; FNC1 & GS1 Application Identifier (AI) parser |
| **ITF / ITF-14** | Outer cartons, logistics | Optional (Mandatory on ITF-14) | **Strict:** ≥ 2 identical frames + quiet-zone/bearer check + min 6 digits | Prevents notorious short-read / partial-stitch misreads |
| **Code 39 (Std & Full ASCII)** | Asset tags, automotive, healthcare | Optional Mod-43 | **Strict:** ≥ 2 identical frames (or 1 frame if Mod-43 enabled) | Optional Mod-43 enforcement toggle; start/stop `*` verification |
| **Code 93** | Postal, logistics, electronics | Mandatory dual Mod-47 (`C` & `K`) | 1 high-conf frame (Tier 1) / 2 frames (Tier 2/3) | High density; E2E decoding |
| **Codabar** | Libraries, blood banks, couriers | Optional | **Strict:** ≥ 2 identical frames + valid A/B/C/D start/stop | Configurable check-digit & start/stop strip options |
| **GS1 DataBar** (Omni / Expanded / Limited) | Fresh produce, coupons, pharma | Mandatory Mod-79 / checksum | 1–2 frames | Stacked & omnidirectional segment reassembly |
| **MSI Plessey / Pharmacode** | Warehouse shelves, pharma (opt-in) | Optional Mod-10 | Opt-in only; ≥ 3 identical frames | Disabled by default to prevent false triggers on non-barcodes |

### 6.2 Companion 2D Symbologies (Convenience Scope)
- **QR Code, Data Matrix, PDF417, Aztec:** Enabled via a clean toggle (on by default in General Mode, auto-disabled in **1D-Only Turbo Mode** to dedicate 100% of frame budget to linear codes). Backed by a fast Rust/open-source 2D decoder with zero bloat.

---

## 7. Core App Features & Scanning Modes

### 7.1 Default Workspace: Live Scan Buffer (Textarea-First Capture)
By default, ScanBro eliminates blocking result dialogs and mode-switching friction by combining the live omnidirectional camera viewfinder with a **large, always-visible scan textarea**:

- **One Scan Per Line:** Every verified barcode decode immediately appends its decoded string as a new line in the textarea (`<value>\n`), auto-scrolling to keep the newest line visible without stealing focus or opening the on-screen keyboard unless the user explicitly taps into the text field to edit.
- **Per-Scan Undo & Redo Controls:**
  - Dedicated **Undo** and **Redo** buttons sit directly in the primary toolbar above/below the textarea.
  - **Undo** removes exactly **one scan** per tap (the most recently appended scan line) and pushes it onto the redo stack; **Redo** restores exactly **one scan** per tap back into the textarea.
  - Recording a new scan appends to the undo stack and clears the redo stack (standard undo/redo semantics).
  - A **Clear** action empties the buffer as a single undoable operation so accidental clears can be reversed with one tap of **Undo**.
  - Manual user edits inside the textarea are tracked cleanly on the same history stack so Undo/Redo never corrupts line integrity.
- **One-Tap Copy to Clipboard:**
  - Prominent **Copy** button copies the full contents of the textarea (all newline-separated barcode values, trimmed cleanly of trailing blank lines) straight to the system clipboard with immediate visual + haptic confirmation (e.g., *"Copied 8 scans"*).
- **Smart Hold-Deduplication (Anti-Spam):**
  - Because captures flow continuously into the textarea without modal pauses, holding the camera over a single barcode must not flood duplicate lines.
  - **Default Policy (*Hold-Lock + Cooldown*):** Once decoded, the same barcode value is suppressed while that tracked barcode stays in frame and for a short configurable cooldown (`1.5 s` default) after leaving view; scanning a *different* barcode captures immediately with zero delay.
  - Optional user toggles in settings: *Allow repeats after cooldown* (default), *Unique values only (ignore any value already in the textarea)*, or *Pause camera after each scan* (for strict single-item workflows).
- **Durable Buffer Persistence & Quick Inspection:**
  - The current textarea contents and undo/redo history survive app backgrounding and accidental restarts via local SQLite persistence.
  - Tapping a compact metadata pill for the latest scan (or opening the History/Inspector drawer) lets power users inspect symbology, decode tier (*Instant E2E*, *Soft-Recovered*, *Multi-Frame*), raw ASCII/control bytes, and parsed GS1 Application Identifiers (GTIN, Lot, Expiry) without cluttering the main textarea.
  - Secondary export actions allow sharing the textarea via the OS Share Sheet or saving as `.txt` / `.csv` / `.json`.

### 7.2 Additional Scanning Modes & Tools
1. **Multi-Barcode Shelf Picker / Precision Target Mode:**
   - Handles shipping labels with 4–6 stacked barcodes or dense retail shelves where auto-capturing every visible barcode would add unwanted lines to the textarea.
   - **Tap-to-Pick:** Outlines every detected barcode in the viewfinder simultaneously with live floating pills; tapping any outline appends only that barcode to the textarea.
   - **Crosshair Aiming Toggle:** Optional tight centre targeting zone for rapid selective picking without tapping the viewfinder.
2. **Photo & Gallery Rescue Mode:**
   - Pick an image from the photo library (or share an image into ScanBro from the OS share sheet).
   - Runs an unconstrained, full-depth pass of the entire pure-Rust pipeline (multi-scale OBB search + multi-radius cylindrical unwrap + 1D deconvolution + soft Viterbi + half-code stitching) since there is no 33 ms real-time frame deadline, appending decoded value(s) into the textarea (or offering selective tap if multiple codes exist in the photo).
3. **"X-Ray" Scan Lab Diagnostic Mode (Power User & Signature Showcase):**
   - Toggleable HUD overlay on the viewfinder showing real-time BroEngine internals:
     - Oriented bounding box, angle ($\theta$), and active scanline overlay.
     - Live 1D composite reflectance waveform oscilloscope overlaid cleanly at the base of the viewfinder.
     - Live telemetry pills: **Pixels/Module (X-dim)**, **Blur $\sigma$**, **Glare %**, **Active Channel (Y / R / G / B / PCA)**, **Active Tier (E2E / Soft Viterbi / Temporal)**, and **Decode Latency (ms)**.
     - **ISO/IEC 15416-Inspired Print/Scan Quality Grade (A–F):** Estimates symbol contrast, minimum edge contrast, modulation, defects, and decodability on captured barcodes (clearly labelled as a *camera-estimated* grade, not a calibrated hardware verifier).
4. **100% Offline Session History & Zero-Network Privacy:**
   - Local private SQLite archive of past scan sessions and individual scan metadata (timestamp, symbology, raw bytes) with instant full-text search and filters.
   - **Strict Zero-Network Guarantee:** No `INTERNET` permission in AndroidManifest, zero outbound network calls on iOS, zero telemetry, zero crash-reporting SDKs leaking payloads, and zero online lookup providers.

---

## 8. UX, Interaction & Visual Design Direction

### 8.1 Design Philosophy: "Tactile Precision Instrument"
ScanBro should feel like a **high-craft optical instrument** — clean, ultra-responsive, utilitarian, and calm, never cluttered with ads, gimmicky laser animations, or noisy chrome.

- **Split Viewfinder + Large Textarea Layout:**
  - In portrait orientation, the top ~45–50% of the screen displays the live edge-to-edge camera viewfinder, while the bottom ~50–55% houses the **large scrollable monospace scan textarea** and its dedicated one-handed action bar (**Undo**, **Redo**, **Copy**, plus scan count badge, **Pause/Resume**, and **Clear**). In landscape orientation, the viewfinder and textarea sit side-by-side.
  - Controls sit in crisp, high-contrast dark surfaces within natural thumb reach; no modal sheets interrupt continuous scanning.
- **No Rigid Framing Box by Default:** Unlike legacy apps that force users to squeeze a barcode into a narrow horizontal slot, ScanBro uses an open viewfinder with subtle corner framing marks. The moment a barcode is spotted at *any* angle, a crisp **oriented AR polygon** snaps onto its exact rotated contour and flashes briefly as its value lands on a new line in the textarea.
- **Smart, Non-Nagging Coaching Cues:** Only display brief plain-language hints when a barcode is localised for `> 1.2s` without decoding, driven by actual engine telemetry:
  - Module width `< 1.6 px` → *"Move slightly closer"*
  - Subject closer than macro minimum focus + low sharpness → *"Hold a touch further back"*
  - Specular clipping `> 20%` → *"Tilt slightly to cut glare"*
  - High frame-to-frame motion delta → *"Hold steady"*
- **Typography & Legibility:**
  - Monospace tabular numerals (e.g., JetBrains Mono / SF Mono) for all decoded payloads, GS1 fields, and X-Ray telemetry so digits `0/O`, `1/I/l`, and `5/S` are unmistakable.
  - High-contrast dark viewfinder chrome with vibrant high-visibility accent for locked AR polygons (e.g., electric lime/amber lock indicator paired with non-colour shape/check indicators for colour-vision accessibility).
- **Haptics, Sound & Accessibility:**
  - Distinct haptic profiles: light subtle tick when tracking acquires an OBB; crisp solid confirmation tap on verified decode; double-tap warning on duplicate/rejected read in batch mode.
  - Audio chime optional (respects device silent switch by default).
  - Full VoiceOver / TalkBack support: spoken real-time framing guidance (*"Barcode detected, slightly tilted — hold steady"*) and immediate spoken payload readout, making ScanBro genuinely useful for blind and low-vision users as well.
  - Minimum 48 × 48 dp touch targets; respect Reduce Motion settings.

---

## 9. System Architecture & Tech Stack

Aligned with a **Rust-first** engineering approach for maximum determinism, SIMD speed, memory safety, and zero cross-platform algorithm drift:

```mermaid
flowchart LR
    subgraph MobileShells["Thin Native Mobile Shells (Simultaneous Launch)"]
        iOS["iOS App (Swift / SwiftUI)<br/>AVFoundation Camera<br/>CoreHaptics / SQLite<br/>(Optional Phase 3B CoreML)"]
        Android["Android App (Kotlin / Compose)<br/>Camera2 API<br/>Vibration / SQLite<br/>(Optional Phase 3B LiteRT)"]
    end

    subgraph FFI["Zero-Copy FFI Boundary (UniFFI / C-ABI)"]
        Bridge["Raw YUV / Plane Pointers<br/>Camera Telemetry &amp; Control Directives<br/>Decoded Events &amp; X-Ray Frame Data"]
    end

    subgraph RustCore["scanbro-core (Rust Crate Workspace)"]
        Loc["scanbro-locate<br/>Structure Tensor + OBB + Tracker"]
        Sig["scanbro-signal<br/>SIMD Scanlines, Glare Mask,<br/>Cross-Ratio &amp; Cylinder Unwrap"]
        Dec["scanbro-decode<br/>Tier 1 E2E + Tier 2 Soft Viterbi/HMM<br/>+ Deconv + Half-Stitch"]
        Fuse["scanbro-fuse<br/>Multi-Frame Super-Res,<br/>LLR Combining &amp; Consensus"]
        Sym["scanbro-symbologies<br/>EAN/UPC, Code 128/GS1, ITF,<br/>Code 39/93, Codabar, DataBar"]
    end

    iOS <--> Bridge
    Android <--> Bridge
    Bridge <--> RustCore
```

### 9.1 Component Breakdown
- **`scanbro-core` (Rust):**
  - Pure, `#![no_std]`-friendly DSP & decoding core where practical, accelerated via `std::arch` / portable SIMD (`NEON` on ARM64 mobile, `AVX2` on desktop benchmark runner, `wasm32-simd` for browser test harness).
  - Zero per-frame heap allocations in the hot loop (pre-allocated scratch arenas for scanlines, FFT/deconvolution buffers, and Viterbi trellises).
  - Exposes a **bidirectional Camera Control Directive API** back to Swift/Kotlin: e.g., `CameraDirective { set_exposure_bias(-1.0), trigger_focus_sweep, switch_macro_lens, set_ae_af_roi(rect), request_rgb_roi(rect), set_torch_level(0.35) }`. This keeps all intelligent camera control logic unified in Rust instead of duplicated across iOS and Android!
- **Thin Native Platform Shells (Simultaneous SwiftUI on iOS & Jetpack Compose on Android):**
  - Own camera session lifecycle, Metal/Vulkan preview surface rendering, native AR overlay canvas, local SQLite storage, haptics, and OS integrations (Share Sheet, clipboard, exports).
  - Zero network permissions (`android.permission.INTERNET` omitted on Android; no outbound network calls on iOS).
- **Binary Footprint & Benchmark-Gated ML Models:**
  - **MVP Pure-Rust Footprint Target:** **≤ 10 MB** installed (zero bundled ML runtimes or model weights!).
  - **Conditional Phase 3B Models (Only if Pure-Rust Benchmarks Show Clear Gaps):**
    - `ScanBro-OBB-Nano` (~1–2 MB INT8): Anchor-free rotated 1D barcode localizer (CoreML / LiteRT).
    - `ScanBro-1DSR-Micro` (~0.5–1 MB INT8): 1D strip super-resolution & deblurring restorer.
    - `ScanBro-HRI-Digits` (~0.5 MB INT8): Optional digits-only CTC OCR model for torn/destroyed barcode fallback.
    - Combined footprint cap even if all Phase 3B models ship: **≤ 18 MB** installed.
- **Desktop / Web Test Harness (`scanbro-bench` in Rust + optional WASM build):**
  - Headless CLI benchmark runner that executes `scanbro-core` across thousands of labelled still images and recorded camera video streams in CI, outputting exact precision/recall, false-positive rate, per-tier breakdown, and microsecond latency histograms on every commit.

---

## 10. Benchmarking, Datasets & QA Validation Plan

You cannot claim to build the most resilient 1D scanner without ruthless, repeatable measurement. ScanBro treats its **Benchmark & Torture-Test Suite** as a first-class engineering deliverable built *before* the mobile UI is polished.

### 10.1 Public Benchmark Datasets
1. **WWU Muenster Barcode Database:** 1,000+ real mobile-captured EAN/UPC images across varied lighting and backgrounds (standard industry baseline).
2. **ArTe-Lab Medium & Rotated 1D Barcode Datasets:** Multi-angle, rotated, perspective-distorted, and multi-barcode EAN-13 images.
3. **InventBar & ParcelBar Datasets:** Complex logistics and warehouse packaging with extreme scale variations, clutter, and shipping-label density.
4. **ZXing-C++ & Open Test Corpora:** Broad symbology coverage (Code 128, Code 39, ITF, Codabar, GS1 DataBar, UPC-E, add-ons, false-positive negative images).

### 10.2 ScanBro Synthetic Degradation & Fuzzing Suite
A deterministic Rust/Python image generator producing paired ground-truth 1D barcodes across every symbology under parameterized physical degradations:
- **Optical Defocus Blur:** Gaussian/disk PSF sweeping $\sigma = 0.5 \to 4.0\text{ px}$.
- **Motion Blur:** Linear directional PSF at $0^\circ\text{–}90^\circ$ relative to bar axis.
- **Perspective Tilt:** Projective yaw/pitch warps up to $\pm 65^\circ$.
- **Cylindrical Curvature:** Simulated wrap angles up to $130^\circ$ on small cans/vials.
- **Specular Glare & Shadows:** Synthetic saturated reflection bands + uneven multiplicative illumination gradients.
- **Print Defects:** Ink spread ($\pm 30\%$ module width), thermal dropouts, diagonal scratches, torn edges, and low Print Contrast Signal (PCS down to 20%).
- **Chromatic & Polarity Stress:** Red/orange/blue/green inks on coloured substrates + inverted white-on-black.
- **Zero-Misread Negative Fuzz Corpus:** 50,000+ non-barcode high-frequency textures (Venetian blinds, air vents, striped fabrics, dense text, QR codes, wooden slats, radiator grilles) + partially cropped ITF/Code 39 labels to mathematically verify `< 1 in 100,000` false-positive guarantees.

### 10.3 Real-World Physical Torture-Test Kit (50 Items)
Head-to-head video-recorded and live-device benchmarking against **Apple Vision**, **Google ML Kit**, **ZXing-C++**, and **ZBar** across iOS (standard + Pro macro iPhones) and Android (Pixel, Samsung flagship, and a budget mid-range device) using 50 curated physical items:
- Glossy curved aluminium drink cans (including matte-black inverted cans and red-ink labels)
- Shrink-wrapped supermarket produce & frozen packs with frost/condensation
- Faded thermal supermarket receipts & worn courier shipping labels
- Crinkled snack bags & flexible pouches
- Tiny high-density Code 128 electronics serial stickers (X-dim `< 0.2 mm`)
- Stacked multi-barcode logistics labels & library book spines (Codabar / Code 39 / ISBN+5)
- Dimly lit (< 10 lux) and harshly backlit (> 10,000 lux outdoor glare) environments

---

## 11. Phased Delivery Roadmap & MVP Acceptance Criteria

### Phase 1: `scanbro-core` Engine & Automated Benchmark Harness (Weeks 1–6)
- Build Rust workspace (`scanbro-locate`, `scanbro-signal`, `scanbro-decode`, `scanbro-fuse`, `scanbro-bench`).
- Implement Tier 2A Structure Tensor localizer, oriented multi-scanline bilinear extractor, glare/scratch masking, rolling envelope normaliser, and auto-inverted polarity.
- Implement Tier 1 Sub-Pixel E2E decoder + Tier 2 Soft-Decision Deformable Template / Viterbi decoder + 1D deconvolution for EAN-13/8, UPC-A/E, Code 128/GS1-128, Code 39, ITF/ITF-14, Codabar, Code 93.
- Wire CI benchmark harness against WWU Muenster, ArTe-Lab, ZXing corpus, and synthetic degradation suite; beat `zxing-cpp` decisively on blurred, tilted, and glare-damaged subsets before shipping mobile UI.

### Phase 2: Simultaneous Native Mobile MVP — iOS & Android (Weeks 7–12)
- Build thin native SwiftUI (iOS) and Jetpack Compose (Android) apps in parallel, bound to the shared pure-Rust `scanbro-core` via UniFFI.
- Implement Stage 1 Machine-Vision Camera Controllers (`AVFoundation` on iOS + `Camera2` on Android: shutter-first AE, ROI metering, anti-glare exposure bias/bracketing, macro lens switching, active focus sweep, smart torch, adaptive RGB channel extraction).
- Implement Stage 5 Temporal Multi-Frame Tracking, Waveform Stacking & Misread Consensus Engine.
- Ship the default split-viewfinder + **large one-scan-per-line textarea** workspace with per-scan **Undo / Redo**, one-tap **Copy to Clipboard**, smart hold-deduplication, Multi-Barcode Tap-to-Pick, Photo/Gallery Rescue, Offline SQLite Session History, TXT/CSV/JSON Export, and **X-Ray Scan Lab Mode** — 100% free, open-source, and zero-network.
- Add optional 2D companion toggle (QR, Data Matrix, PDF417, Aztec).

### Phase 3A: Pure-Rust Extreme Resilience Ceiling & Empirical Benchmark Gate (Weeks 13–16)
Push pure-Rust classical CV, geometry, soft-Viterbi, and temporal fusion to its absolute limit first:
- Add **Cylindrical / Curved Surface Unwrapping** and **1D Projective Cross-Ratio Rectification** for ±60° tilt and wrapped cans/bottles/tubes.
- Add **Spatial & Temporal EAN/UPC Half-Code Stitching** and **Multi-Frame Soft LLR Accumulation**.
- Add **GS1 DataBar** family support and full GS1 AI human-readable inspector.
- **Empirical Gate:** Run full public datasets (WWU Muenster, ArTe-Lab, InventBar/ParcelBar), synthetic degradation suite, and the 50-item physical torture-test kit head-to-head against Apple Vision, Google ML Kit, and `zxing-cpp`. Catalogue exact remaining failure modes before deciding whether any ML/NPU work is justified.

### Phase 3B: Conditional NPU Rescue (Only If Justified by Phase 3A Gate)
Only build and ship the specific quantized INT8 model(s) that measurably close remaining benchmark gaps without regressing battery, thermal, or binary-size targets:
- **`ScanBro-OBB-Nano`** (Tier 2B NPU fallback) — only if classical Structure Tensor misses cluttered/heavily blurred localizations.
- **`ScanBro-1DSR-Micro`** (Tier 3 1D strip restoration) — only if soft-Viterbi + 1D deconvolution + temporal stacking still leave notable blur/sub-Nyquist failures.
- **Opt-in `ScanBro-HRI-Digits`** (HRI OCR fusion) — only if physically torn/obscured label recovery is prioritized, always explicitly badged.

### Phase 4: Open-Source Power Workflows & Ecosystem (Post-Launch)
- Custom scan profiles (e.g., *Warehouse ITF/Code 128*, *Retail Fast*, *Library/ISBN*, *Strict Checksum Audit*).
- Publish `scanbro-core` as a well-documented open-source Rust crate (plus WASM demo) for the wider community.
- Optional opt-in Bluetooth HID wireless keyboard-wedge mode so ScanBro can act as a zero-network wireless barcode scanner for a PC.

### MVP Acceptance Criteria (Phase 2 Release Gate)
1. **Omnidirectional Lock:** Decodes EAN-13, UPC-A, Code 128, Code 39, ITF-14, and Codabar reliably across `0°–360°` rotation and up to `±45°` perspective tilt without requiring manual alignment inside a horizontal box.
2. **Benchmark Superiority:** Outperforms stock `zxing-cpp` and `ZBar` by ≥ 20 percentage points on the ScanBro degraded benchmark (blur, glare, uneven lighting, low light, curved cans) while matching or beating Apple Vision / Google ML Kit on median time-to-decode across challenging 1D physical items.
3. **Zero-Misread Integrity:** Achieves `0` false positives across the 50,000-image non-barcode fuzzing suite and `< 1 in 100,000` substitution errors on degraded checked symbologies; ITF and Code 39 strictly enforce multi-frame consensus and quiet-zone checks.
4. **Camera Control Proof:** Verified on representative iOS and Android devices that macro lens switching activates cleanly on close-up dense barcodes, shutter speed stays motion-frozen in dim rooms, and anti-glare exposure adjustment recovers glossy-wrap codes without manual user taps.
5. **Sustained Thermal Performance:** Runs continuous scanning for 5 consecutive minutes at ≥ 30 fps without thermal throttling crashes, OOMs, or UI frame drops.
6. **Core UX Flows:** Cold start to live camera ≤ 600 ms; default split-viewfinder appends each verified scan as one line in the large monospace textarea without duplicate-hold flooding; **Undo** and **Redo** reliably remove and restore exactly one scan per tap; **Copy** places the full textarea contents on the system clipboard in one tap; Multi-Barcode Picker, Gallery Rescue, and X-Ray Diagnostic Mode all function 100% offline with zero network permissions required.
7. **Accessibility:** Full VoiceOver / TalkBack support for scanning feedback, result readout, and history navigation.

---

## 12. Risks, Trade-Offs & Open Decisions

### 12.1 Key Technical & Product Risks

| Risk | Severity | Mitigation |
| :--- | :--- | :--- |
| **Android Camera2 Fragmentation** (OEMs vary wildly in `CONTROL_AE_MODE_OFF`, physical macro ID exposure, and torch granularity) | High | Maintain a lightweight device-capability profile & runtime probe (`CameraCharacteristics` capability checks); gracefully fall back to exposure-bias bracketing and digital crop on restricted devices rather than assuming full manual sensor support. |
| **Thermal Throttling & Battery Drain** (60 fps + continuous focus sweeps + optional NPU can heat up older phones) | High | Strict adaptive cascade: cheap Tier 2A + Tier 1 fast path handles most frames in `< 6 ms`; auto-idle camera/engine after 30s of inactivity, when paused, or while the user is actively editing the textarea. |
| **Neural Hallucination in Tier 3 Restoration / OCR** | Critical | Architectural hard rule: neural models only enhance waveforms or propose constrained priors; final acceptance **must** pass deterministic symbology grammar + checksum + multi-frame consensus. OCR-assisted results are always visibly badged and can be disabled globally. |
| **False Positives on Weak Symbologies (ITF, Code 39, MSI)** | High | Enforce strict multi-frame temporal consensus, quiet-zone flatness, and minimum-length rules by default; keep MSI/Pharmacode opt-in. |
| **iOS/Android App Store Discoverability & Commoditisation** | Medium | Differentiate sharply via unmistakable speed on impossible barcodes, zero ads/subscriptions-wall friction, the viral **X-Ray Scan Lab** mode, and optional Wireless PC Wedge mode. |

### 12.2 Remaining Implementation Details
All major product-scope decisions are confirmed in [Section 1.1](#11-confirmed-product-decisions) (free & open-source, simultaneous iOS + Android launch sharing `scanbro-core`, pure-Rust benchmark gate before any NPU models, zero online lookup providers / zero network permissions, and a default live split-viewfinder + one-scan-per-line textarea with per-scan Undo/Redo and one-tap Copy to Clipboard).

Minor engineering details to pick during repository setup:
1. **Open-Source Licence:** Choose permissive (`MIT` / `Apache-2.0` dual licence, idiomatic for the Rust ecosystem) vs. copyleft (`GPLv3` / `AGPLv3` for the app shells, `Apache-2.0`/`MIT` for `scanbro-core`).
2. **Minimum Supported OS Versions:** Baseline target recommendation: **iOS 16+** (clean SwiftUI + modern AVFoundation macro APIs) and **Android 10 / API 29+** (reliable Camera2 logical/physical multi-camera APIs).
3. **2D Companion Decoder Crate:** Select the lightest, cleanest pure-Rust 2D decoder crate(s) (e.g., `rxing` subset or lightweight QR/DataMatrix crates) so the optional 2D companion toggle adds minimal compile time and binary size.

---

## 13. Key Research & Technical References

- **Deformable Templates & Probabilistic 1D Decoding:** O. Gallo & R. Manduchi, *"Reading 1-D Barcodes with Mobile Phones Using Deformable Templates,"* IEEE TPAMI (2011) — foundational proof that bypassing early binarization via gray-level deformable templates and MLE dramatically outperforms thresholding under mobile blur and noise.
- **Robust Camera-Phone 1D Decoding & Probabilistic Models:** S. Wachenfeld, S. Terlunen, X. Jiang, *"Robust Recognition of 1-D Barcodes Using Camera Phones,"* ICPR (2008) — WWU Muenster Barcode Database and scanline probability modeling.
- **Structure Tensor & Orientation-Invariant 1D Localization:** G. Sörös & C. Flörkemeier, *"Blur-Resistant Joint 1D and 2D Barcode Localization for Smartphones,"* MUM (2013) — gradient structure tensor anisotropy for rotation- and blur-tolerant localization.
- **Projective Geometry & Cross-Ratio Invariance:** 1D projective transformation and cross-ratio self-calibration for obliquely tilted linear barcodes without full 2D camera calibration.
- **Edge-to-Similar-Edge (E2E) Decoding & ISO/IEC 15416:** ISO/IEC 15416 linear barcode print-quality specification and `zxing-cpp` modern E2E (`PatternView` / `RowDecoder`) reference algorithms neutralizing uniform ink spread / dot gain.
- **Lightweight Mobile NPU OBB & 1D Restoration (2024–2026):** *YOLO-Barcode*, *BaFaLo*, GWD/KLD continuous angular loss for INT8 quantization, and lightweight separable-convolution U-Net / SR architectures trained on synthetic degradation suites.
- **Standard Evaluation Datasets:** WWU Muenster BarcodeDB, ArTe-Lab 1D Medium & Rotated Datasets (University of Insubria), InventBar & ParcelBar logistics benchmarks.
