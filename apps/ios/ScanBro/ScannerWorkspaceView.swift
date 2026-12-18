import AVFoundation
import PhotosUI
import SwiftUI

private let accentLime = Color(red: 0.78, green: 0.96, blue: 0.25)
private let accentAmber = Color(red: 1.0, green: 0.72, blue: 0.30)

/// Complete ScanBro iOS Capture Workspace (PRD Section 7 & 8):
/// Split live viewfinder + large monospace one-scan-per-line textarea with per-scan
/// Undo / Redo, one-tap Copy, live AR polygons, Multi-Barcode Tap-to-Pick, Crosshair aim,
/// X-Ray Scan Lab oscilloscope, PhotosPicker Gallery Rescue, and Offline History/GS1 Inspector.
struct ScannerWorkspaceView: View {
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var camera = CameraController()
    @State private var copiedBanner: String?
    @State private var showInspectorSheet = false
    @State private var selectedPhoto: PhotosPickerItem?
    @State private var focusTapPoint: CGPoint?

    var body: some View {
        GeometryReader { geo in
            let isLandscape = geo.size.width > geo.size.height
            Group {
                if isLandscape {
                    HStack(spacing: 0) {
                        viewfinderPane.frame(width: geo.size.width * 0.48)
                        bufferPane
                    }
                } else {
                    VStack(spacing: 0) {
                        viewfinderPane.frame(height: geo.size.height * 0.46)
                        bufferPane
                    }
                }
            }
        }
        .background(Color.black.ignoresSafeArea())
        .onAppear { camera.start() }
        .onDisappear { camera.stop() }
        .onChange(of: scenePhase) { phase in
            switch phase {
            case .active:
                camera.start()
            case .background:
                camera.stopScanning(clearOverlay: false)
                camera.stop()
            default:
                break
            }
        }
        .onChange(of: selectedPhoto) { item in
            guard let item = item else { return }
            Task {
                if let data = try? await item.loadTransferable(type: Data.self),
                   let uiImage = UIImage(data: data) {
                    camera.rescuePhoto(uiImage)
                }
            }
        }
        .sheet(isPresented: $showInspectorSheet) {
            InspectorSheetView(camera: camera)
                .presentationDetents([.medium, .large])
        }
    }

    private var viewfinderPane: some View {
        GeometryReader { geo in
            ZStack {
                CameraPreviewView(session: camera.session)
                    .ignoresSafeArea(edges: .top)
                    .contentShape(Rectangle())
                    .onTapGesture { location in
                        focusTapPoint = location
                        let pt = mapIosViewPointToSensor(location: location, size: geo.size)
                        camera.focusAt(sensorPoint: pt)
                        DispatchQueue.main.asyncAfter(deadline: .now() + 0.85) {
                            if focusTapPoint == location {
                                focusTapPoint = nil
                            }
                        }
                    }

                // Bounded scan box + red laser guide + locked AR polygon + tap-to-focus ring
                ArPolygonOverlay(
                    snapshot: camera.snapshot,
                    isScanning: camera.isScanning,
                    focusTapPoint: focusTapPoint,
                    onGeometryReady: { x, y, w, h, angle in
                        camera.updateScanRegion(x: x, y: y, width: w, height: h, laserAngleRad: angle)
                    }
                )
                .allowsHitTesting(false)

                // Top utility chip strip + bottom guide caption
                VStack {
                    HStack(spacing: 6) {
                        modeChip("X-Ray", active: camera.xrayEnabled) { camera.toggleXRay() }
                        modeChip("Pick", active: camera.tapToPickMode) { camera.togglePickMode() }

                        PhotosPicker(selection: $selectedPhoto, matching: .images) {
                            Text("Photo")
                                .font(.system(size: 11, weight: .semibold, design: .monospaced))
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(Color.black.opacity(0.72))
                                .foregroundColor(.white)
                                .clipShape(RoundedRectangle(cornerRadius: 12))
                        }

                        modeChip("Lab", active: false) { showInspectorSheet = true }
                        Spacer()

                        if let banner = copiedBanner {
                            Text(banner)
                                .font(.system(.caption, design: .monospaced).weight(.bold))
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(accentLime)
                                .foregroundColor(.black)
                                .clipShape(Capsule())
                        }
                    }
                    .padding(10)

                    Spacer()

                    // Smart non-nagging coaching cue
                    if let cue = camera.snapshot.coaching_cue {
                        Text(cue)
                            .font(.system(size: 13, weight: .medium, design: .monospaced))
                            .foregroundColor(accentAmber)
                            .padding(.horizontal, 14)
                            .padding(.vertical, 8)
                            .background(Color.black.opacity(0.78))
                            .clipShape(Capsule())
                    }

                    Spacer()

                    // Multi-Barcode Tap-to-Pick floating pills
                    if camera.tapToPickMode && !camera.snapshot.results.isEmpty {
                        VStack(spacing: 6) {
                            ForEach(camera.snapshot.results.prefix(4)) { item in
                                Button(action: { camera.pickBarcode(item) }) {
                                    HStack(spacing: 8) {
                                        Text("+ \(item.payload)")
                                            .font(.system(size: 13, weight: .bold, design: .monospaced))
                                            .foregroundColor(accentLime)
                                        Text(item.symbology)
                                            .font(.system(size: 11))
                                            .foregroundColor(.gray)
                                    }
                                    .padding(.horizontal, 12)
                                    .padding(.vertical, 8)
                                    .background(Color(white: 0.10).opacity(0.92))
                                    .clipShape(RoundedRectangle(cornerRadius: 10))
                                }
                            }
                        }
                        .padding(.bottom, 8)
                    }

                    if !camera.xrayEnabled {
                        Text(camera.isScanning ? "Scanning inside frame…" : "Line up barcode with red line · Tap to focus")
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundColor(camera.isScanning ? accentLime : Color.white.opacity(0.78))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 4)
                            .background(Color.black.opacity(0.55))
                            .clipShape(RoundedRectangle(cornerRadius: 10))
                            .padding(.bottom, 10)
                    }

                    // Live X-Ray Scan Lab oscilloscope HUD
                    if camera.xrayEnabled, let xr = camera.snapshot.xray {
                        XRayHudView(xray: xr)
                            .padding(.horizontal, 8)
                            .padding(.bottom, 8)
                    }
                }
            }
        }
    }

    private func mapIosViewPointToSensor(location: CGPoint, size: CGSize) -> CGPoint {
        let w = max(size.width, 1)
        let h = max(size.height, 1)
        let isPortrait = h >= w
        let dispW: CGFloat = isPortrait ? 1080 : 1920
        let dispH: CGFloat = isPortrait ? 1920 : 1080
        let scale = max(w / dispW, h / dispH)
        let drawnW = dispW * scale
        let drawnH = dispH * scale
        let offsetX = (w - drawnW) * 0.5
        let offsetY = (h - drawnH) * 0.5

        let nx = ((location.x - offsetX) / drawnW).clamped(to: 0...1)
        let ny = ((location.y - offsetY) / drawnH).clamped(to: 0...1)
        return isPortrait ? CGPoint(x: ny, y: 1.0 - nx) : CGPoint(x: nx, y: ny)
    }

    private var bufferPane: some View {
        VStack(spacing: 0) {
            // Large primary scan trigger button in the thumb zone
            Button(action: { camera.toggleScan() }) {
                HStack(spacing: 10) {
                    if camera.isScanning {
                        ProgressView()
                            .tint(accentAmber)
                        Text("SCANNING…  TAP TO STOP")
                            .font(.system(.subheadline, design: .monospaced).weight(.bold))
                            .foregroundColor(accentAmber)
                    } else {
                        Text("SCAN BARCODE")
                            .font(.system(.headline, design: .monospaced).weight(.heavy))
                            .foregroundColor(.black)
                    }
                }
                .frame(maxWidth: .infinity)
                .frame(height: 56)
                .background(camera.isScanning ? Color(red: 0.17, green: 0.14, blue: 0.07) : accentLime)
                .overlay(
                    RoundedRectangle(cornerRadius: 14)
                        .stroke(camera.isScanning ? accentAmber : Color.clear, lineWidth: 2)
                )
                .clipShape(RoundedRectangle(cornerRadius: 14))
            }
            .padding(.horizontal, 12)
            .padding(.top, 10)
            .padding(.bottom, 6)
            .background(Color(white: 0.11))
            .accessibilityLabel(camera.isScanning ? "Stop scanning" : "Start scanning barcode")

            // Secondary one-handed toolbar
            HStack(spacing: 8) {
                Button(action: { camera.undo() }) {
                    Label("Undo", systemImage: "arrow.uturn.backward")
                        .labelStyle(.titleOnly)
                        .font(.system(.subheadline, design: .monospaced))
                        .frame(minWidth: 48, minHeight: 44)
                }
                .disabled(!camera.canUndo)
                .opacity(camera.canUndo ? 1.0 : 0.35)
                .accessibilityLabel("Undo last scan")

                Button(action: { camera.redo() }) {
                    Label("Redo", systemImage: "arrow.uturn.forward")
                        .labelStyle(.titleOnly)
                        .font(.system(.subheadline, design: .monospaced))
                        .frame(minWidth: 48, minHeight: 44)
                }
                .disabled(!camera.canRedo)
                .opacity(camera.canRedo ? 1.0 : 0.35)
                .accessibilityLabel("Redo scan")

                Spacer()

                Text("\(camera.scanCount)")
                    .font(.system(.caption, design: .monospaced).weight(.bold))
                    .padding(.horizontal, 9)
                    .padding(.vertical, 4)
                    .background(Color.white.opacity(0.14))
                    .clipShape(Capsule())

                Button(action: { camera.clear() }) {
                    Image(systemName: "trash")
                        .foregroundColor(Color(red: 1.0, green: 0.54, blue: 0.50))
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("Clear all scans")

                Button(action: {
                    let count = camera.copyToClipboard()
                    copiedBanner = "Copied \(count) scan\(count == 1 ? "" : "s")"
                    DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
                        copiedBanner = nil
                    }
                }) {
                    Text("Copy")
                        .font(.system(.subheadline, design: .monospaced).weight(.bold))
                        .padding(.horizontal, 14)
                        .frame(minHeight: 44)
                        .foregroundColor(accentLime)
                        .overlay(
                            RoundedRectangle(cornerRadius: 10)
                                .stroke(accentLime, lineWidth: 1.5)
                        )
                }
                .accessibilityLabel("Copy all scans to clipboard")
            }
            .padding(.horizontal, 10)
            .padding(.bottom, 6)
            .background(Color(white: 0.11))
            .foregroundColor(.white)

            // Compact latest-scan telemetry strip
            if let latest = camera.latestDecoded {
                Button(action: { showInspectorSheet = true }) {
                    HStack(spacing: 8) {
                        Text("\(latest.symbology) · \(latest.tier)")
                            .foregroundColor(accentLime)
                        if !latest.grade.isEmpty {
                            Text("Grade \(latest.grade)")
                                .foregroundColor(.gray)
                        }
                        if !latest.gs1.isEmpty {
                            Text("GS1 (\(latest.gs1.count) AIs)")
                                .foregroundColor(accentAmber)
                        }
                        Spacer()
                    }
                    .font(.system(size: 11, design: .monospaced))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 5)
                    .background(Color(white: 0.09))
                }
            }

            // Large scrollable monospace textarea (one scan per line)
            TextEditor(text: Binding(
                get: { camera.scanText },
                set: { newVal in
                    camera.scanText = newVal
                    camera.applyManualEdit(newVal)
                }
            ))
            .font(.system(size: 16, weight: .regular, design: .monospaced))
            .scrollContentBackground(.hidden)
            .background(Color(white: 0.07))
            .foregroundColor(.white)
            .padding(.horizontal, 8)
            .accessibilityLabel("Scanned barcodes, one per line")
        }
        .background(Color(white: 0.07))
    }

    private func modeChip(_ title: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 11, weight: .semibold, design: .monospaced))
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(active ? accentLime : Color.black.opacity(0.72))
                .foregroundColor(active ? .black : .white)
                .clipShape(RoundedRectangle(cornerRadius: 12))
        }
    }
}

private struct ArPolygonOverlay: View {
    let snapshot: FrameSnapshot
    let isScanning: Bool
    let focusTapPoint: CGPoint?
    let onGeometryReady: (Float, Float, Float, Float, Float) -> Void

    private let boxLeft: CGFloat = 0.07
    private let boxRight: CGFloat = 0.93
    private let boxTop: CGFloat = 0.33
    private let boxBottom: CGFloat = 0.67

    var body: some View {
        GeometryReader { geo in
            Canvas { ctx, size in
                let w = size.width
                let h = size.height
                guard w > 0, h > 0 else { return }

                // 1. Bounded scan window + dimmed scrim outside box
                let bL = boxLeft * w
                let bR = boxRight * w
                let bT = boxTop * h
                let bB = boxBottom * h
                let bW = bR - bL
                let bH = bB - bT
                let scrim = Color.black.opacity(0.54)
                ctx.fill(Path(CGRect(x: 0, y: 0, width: w, height: bT)), with: .color(scrim))
                ctx.fill(Path(CGRect(x: 0, y: bB, width: w, height: h - bB)), with: .color(scrim))
                ctx.fill(Path(CGRect(x: 0, y: bT, width: bL, height: bH)), with: .color(scrim))
                ctx.fill(Path(CGRect(x: bR, y: bT, width: w - bR, height: bH)), with: .color(scrim))

                let frameColor = (isScanning || !snapshot.results.isEmpty) ? accentLime : Color.white.opacity(0.88)
                ctx.stroke(Path(CGRect(x: bL, y: bT, width: bW, height: bH)), with: .color(frameColor.opacity(0.25)), lineWidth: 1.5)

                let cLen = min(max(min(bW, bH) * 0.16, 16), 34)
                var corners = Path()
                corners.move(to: CGPoint(x: bL, y: bT + cLen)); corners.addLine(to: CGPoint(x: bL, y: bT)); corners.addLine(to: CGPoint(x: bL + cLen, y: bT))
                corners.move(to: CGPoint(x: bR - cLen, y: bT)); corners.addLine(to: CGPoint(x: bR, y: bT)); corners.addLine(to: CGPoint(x: bR, y: bT + cLen))
                corners.move(to: CGPoint(x: bR, y: bB - cLen)); corners.addLine(to: CGPoint(x: bR, y: bB)); corners.addLine(to: CGPoint(x: bR - cLen, y: bB))
                corners.move(to: CGPoint(x: bL + cLen, y: bB)); corners.addLine(to: CGPoint(x: bL, y: bB)); corners.addLine(to: CGPoint(x: bL, y: bB - cLen))
                ctx.stroke(corners, with: .color(frameColor), style: StrokeStyle(lineWidth: 3.5, lineCap: .round, lineJoin: .round))

                // 2. Horizontal red laser alignment line
                let midY = (bT + bB) * 0.5
                var laser = Path()
                laser.move(to: CGPoint(x: bL + 10, y: midY))
                laser.addLine(to: CGPoint(x: bR - 10, y: midY))
                ctx.stroke(laser, with: .color(Color.red.opacity(isScanning ? 0.45 : 0.28)), style: StrokeStyle(lineWidth: isScanning ? 7 : 5, lineCap: .round))
                ctx.stroke(laser, with: .color(Color.red), style: StrokeStyle(lineWidth: isScanning ? 2.5 : 2.0, lineCap: .round))

                // 3. Verified locked barcode polygon
                if !snapshot.results.isEmpty {
                    let isPortrait = h >= w
                    let dispW: CGFloat = isPortrait ? 1080 : 1920
                    let dispH: CGFloat = isPortrait ? 1920 : 1080
                    let scale = max(w / dispW, h / dispH)
                    let drawnW = dispW * scale
                    let drawnH = dispH * scale
                    let offsetX = (w - drawnW) * 0.5
                    let offsetY = (h - drawnH) * 0.5

                    func mapPoint(_ pt: [Float]) -> CGPoint {
                        let u = CGFloat(pt[0])
                        let v = CGFloat(pt[1])
                        let nx = isPortrait ? (1.0 - v) : u
                        let ny = isPortrait ? u : v
                        return CGPoint(x: offsetX + nx * drawnW, y: offsetY + ny * drawnH)
                    }

                    for res in snapshot.results where res.polygon.count == 4 {
                        var path = Path()
                        path.move(to: mapPoint(res.polygon[0]))
                        for i in 1..<4 {
                            path.addLine(to: mapPoint(res.polygon[i]))
                        }
                        path.closeSubpath()
                        ctx.fill(path, with: .color(accentLime.opacity(0.16)))
                        ctx.stroke(path, with: .color(accentLime), lineWidth: 3.5)
                    }
                }

                // 4. Tap-to-focus indicator ring
                if let tap = focusTapPoint {
                    let ring = Path(ellipseIn: CGRect(x: tap.x - 24, y: tap.y - 24, width: 48, height: 48))
                    ctx.fill(ring, with: .color(accentLime.opacity(0.20)))
                    ctx.stroke(ring, with: .color(accentLime.opacity(0.90)), lineWidth: 2)
                }
            }
            .clipped()
            .onAppear { reportScanRegion(size: geo.size) }
            .onChange(of: geo.size) { newSize in reportScanRegion(size: newSize) }
        }
    }

    private func reportScanRegion(size: CGSize) {
        let w = size.width
        let h = size.height
        guard w > 0, h > 0 else { return }
        let isPortrait = h >= w
        let dispW: CGFloat = isPortrait ? 1080 : 1920
        let dispH: CGFloat = isPortrait ? 1920 : 1080
        let scale = max(w / dispW, h / dispH)
        let drawnW = dispW * scale
        let drawnH = dispH * scale
        let offsetX = (w - drawnW) * 0.5
        let offsetY = (h - drawnH) * 0.5

        let nx0 = ((boxLeft * w - offsetX) / drawnW).clamped(to: 0...1)
        let nx1 = ((boxRight * w - offsetX) / drawnW).clamped(to: 0...1)
        let ny0 = ((boxTop * h - offsetY) / drawnH).clamped(to: 0...1)
        let ny1 = ((boxBottom * h - offsetY) / drawnH).clamped(to: 0...1)

        if isPortrait {
            let u0 = Float(ny0)
            let u1 = Float(ny1)
            let v0 = Float(1.0 - nx1)
            let v1 = Float(1.0 - nx0)
            onGeometryReady(u0, v0, max(0.06, u1 - u0), max(0.06, v1 - v0), Float.pi / 2.0)
        } else {
            onGeometryReady(Float(nx0), Float(ny0), Float(max(0.06, nx1 - nx0)), Float(max(0.06, ny1 - ny0)), 0.0)
        }
    }
}

private extension Comparable {
    func clamped(to range: ClosedRange<Self>) -> Self {
        min(max(self, range.lowerBound), range.upperBound)
    }
}

private struct XRayHudView: View {
    let xray: XRaySnapshot

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text("X-RAY · \(xray.tier.isEmpty ? "SCAN" : xray.tier) · Grade \(xray.grade.isEmpty ? "-" : xray.grade)")
                    .foregroundColor(accentLime)
                    .fontWeight(.bold)
                Spacer()
                Text(String(format: "X=%.1fpx σ=%.1f Glare=%d%% %dms", xray.x_dim_px, xray.blur_sigma_px, Int(xray.glare_ratio * 100), xray.latency_us / 1000))
                    .foregroundColor(.gray)
            }
            .font(.system(size: 10, design: .monospaced))

            Canvas { ctx, size in
                guard xray.waveform.count >= 2 else { return }
                var path = Path()
                let step = size.width / CGFloat(xray.waveform.count - 1)
                for (i, v) in xray.waveform.enumerated() {
                    let x = CGFloat(i) * step
                    let y = size.height * (1.0 - CGFloat(min(max(v, 0), 1)))
                    if i == 0 { path.move(to: CGPoint(x: x, y: y)) } else { path.addLine(to: CGPoint(x: x, y: y)) }
                }
                ctx.stroke(path, with: .color(accentLime), lineWidth: 1.8)
            }
            .frame(height: 44)
        }
        .padding(8)
        .background(Color.black.opacity(0.82))
        .clipShape(RoundedRectangle(cornerRadius: 10))
    }
}

private struct InspectorSheetView: View {
    @ObservedObject var camera: CameraController
    @State private var query = ""

    var body: some View {
        NavigationStack {
            List {
                if let latest = camera.latestDecoded, !latest.gs1.isEmpty {
                    Section("GS1 Application Identifiers") {
                        ForEach(latest.gs1) { el in
                            HStack {
                                Text("(\(el.ai)) \(el.label)").font(.caption).foregroundColor(accentAmber)
                                Spacer()
                                Text(el.value).font(.system(.caption, design: .monospaced))
                            }
                        }
                    }
                }

                Section("Deduplication Policy") {
                    Picker("Policy", selection: Binding(
                        get: { camera.dedupPolicy },
                        set: { camera.setDedupPolicy($0) }
                    )) {
                        Text("Hold-Lock + 1.5s Cooldown").tag(UInt8(0))
                        Text("Unique Values Only").tag(UInt8(1))
                        Text("Pause After Each Scan").tag(UInt8(2))
                    }
                    .pickerStyle(.segmented)
                }

                Section("Offline Export (Share Sheet)") {
                    HStack(spacing: 12) {
                        ShareLink(item: camera.exportPayload(format: "txt")) { Text("Share TXT") }
                        ShareLink(item: camera.exportPayload(format: "csv")) { Text("Share CSV") }
                        ShareLink(item: camera.exportPayload(format: "json")) { Text("Share JSON") }
                    }
                    .font(.system(.subheadline, design: .monospaced))
                }

                Section("Offline Scan History") {
                    TextField("Search payloads or symbology...", text: $query)
                        .onChange(of: query) { q in camera.searchHistory(q) }
                    ForEach(camera.historyRecords) { rec in
                        HStack {
                            Text(rec.payload).font(.system(.subheadline, design: .monospaced))
                            Spacer()
                            Text("\(rec.symbology) · \(rec.tier)")
                                .font(.caption2)
                                .foregroundColor(.gray)
                        }
                    }
                }
            }
            .navigationTitle("ScanBro Lab & History")
        }
    }
}

struct CameraPreviewView: UIViewRepresentable {
    let session: AVCaptureSession

    func makeUIView(context: Context) -> PreviewUIView {
        let view = PreviewUIView()
        view.previewLayer.session = session
        view.previewLayer.videoGravity = .resizeAspectFill
        return view
    }

    func updateUIView(_ uiView: PreviewUIView, context: Context) {}

    final class PreviewUIView: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
    }
}
