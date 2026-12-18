import AVFoundation
import CoreMedia
import Foundation
import ScanBroFFI
import UIKit

/// Stage 1 Machine-Vision AVFoundation Camera Controller driven by Rust `CameraDirective`s.
///
/// Implements shutter-first motion freeze, dynamic hardware AE/AF ROI metering,
/// anti-glare EV bias & 2-frame bracketing, automatic ultra-wide macro lens switching,
/// throttled anti-hunt focus sweeps, adaptive low-glare torch levels, VoiceOver announcements,
/// Photo/Gallery Rescue, and offline SQLite3 buffer persistence.
final class CameraController: NSObject, ObservableObject {
    let session = AVCaptureSession()
    private let videoQueue = DispatchQueue(label: "dev.scanbro.video", qos: .userInteractive)
    private let bridge = ScanBroSessionBridge()
    private let historyStore = ScanHistoryStore()

    private var activeDevice: AVCaptureDevice?
    private var isSessionConfigured = false
    private var bracketToggle = false
    private var isPausedInternal = true

    @Published var scanText: String = ""
    @Published var scanCount: Int = 0
    @Published var canUndo: Bool = false
    @Published var canRedo: Bool = false
    @Published var isScanning: Bool = false
    @Published var xrayEnabled: Bool = false
    @Published var tapToPickMode: Bool = false
    @Published var crosshairMode: Bool = false
    @Published var dedupPolicy: UInt8 = 2
    @Published var snapshot: FrameSnapshot = .empty
    @Published var latestDecoded: DecodedItem?
    @Published var historyRecords: [HistoryRecord] = []

    private let lockHaptic = UIImpactFeedbackGenerator(style: .medium)
    private let subtleHaptic = UIImpactFeedbackGenerator(style: .light)

    override init() {
        super.init()
        lockHaptic.prepare()
        subtleHaptic.prepare()

        bridge.setDedupPolicy(2, cooldownMs: 0)
        bridge.setPaused(true)

        // Restore durable textarea buffer from offline SQLite across restarts
        let restored = historyStore.loadActiveBuffer()
        if !restored.isEmpty {
            let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
            bridge.applyManualEdit(restored, timestampMs: nowMs)
            syncBufferUI()
        }
        historyRecords = historyStore.searchHistory("")
    }

    func start() {
        videoQueue.async { [weak self] in
            guard let self = self else { return }
            if !self.isSessionConfigured {
                self.configureSession()
                self.isSessionConfigured = true
            }
            if !self.session.isRunning {
                self.session.startRunning()
            }
        }
    }

    func stop() {
        videoQueue.async { [weak self] in
            guard let self = self else { return }
            if self.session.isRunning {
                self.session.stopRunning()
            }
        }
    }

    func toggleScan() {
        if isScanning {
            stopScanning(clearOverlay: true)
        } else {
            startScanning()
        }
    }

    func startScanning() {
        subtleHaptic.impactOccurred()
        snapshot = .empty
        bridge.setPaused(false)
        isPausedInternal = false
        isScanning = true
    }

    func stopScanning(clearOverlay: Bool) {
        isPausedInternal = true
        bridge.setPaused(true)
        isScanning = false
        resetCameraAdjustments()
        if clearOverlay {
            snapshot = .empty
        }
    }

    func focusAt(sensorPoint pt: CGPoint) {
        videoQueue.async { [weak self] in
            guard let device = self?.activeDevice else { return }
            try? device.lockForConfiguration()
            if device.isFocusPointOfInterestSupported {
                device.focusPointOfInterest = pt
            }
            if device.isExposurePointOfInterestSupported {
                device.exposurePointOfInterest = pt
            }
            if device.isFocusModeSupported(.continuousAutoFocus) {
                device.focusMode = .continuousAutoFocus
            } else if device.isFocusModeSupported(.autoFocus) {
                device.focusMode = .autoFocus
            }
            if device.isExposureModeSupported(.continuousAutoExposure) {
                device.exposureMode = .continuousAutoExposure
            }
            device.unlockForConfiguration()
        }
    }

    func updateScanRegion(x: Float, y: Float, width: Float, height: Float, laserAngleRad: Float) {
        bridge.setScanRegion(x: x, y: y, width: width, height: height, laserAngleRad: laserAngleRad)
    }

    private func resetCameraAdjustments() {
        videoQueue.async { [weak self] in
            guard let device = self?.activeDevice else { return }
            try? device.lockForConfiguration()
            device.setExposureTargetBias(0.0, completionHandler: nil)
            if device.hasTorch {
                device.torchMode = .off
            }
            device.unlockForConfiguration()
        }
    }

    func toggleXRay() {
        xrayEnabled.toggle()
        bridge.setXRayEnabled(xrayEnabled)
    }

    func togglePickMode() {
        tapToPickMode.toggle()
        bridge.setPickMode(tapToPickMode)
    }

    func toggleCrosshair() {
        crosshairMode.toggle()
        bridge.setCrosshairMode(crosshairMode)
    }

    func setDedupPolicy(_ policy: UInt8) {
        dedupPolicy = policy
        bridge.setDedupPolicy(policy, cooldownMs: 1500)
    }

    func pickBarcode(_ item: DecodedItem) {
        let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
        if bridge.appendManual(payload: item.payload, symbology: item.symbology, timestampMs: nowMs) {
            stopScanning(clearOverlay: false)
            lockHaptic.impactOccurred()
            historyStore.recordScan(item, timestampMs: Int64(nowMs))
            latestDecoded = item
            syncBufferUI()
            historyRecords = historyStore.searchHistory("")
            announceVoiceOver("Scanned \(item.symbology), \(item.payload)")
        }
    }

    func rescuePhoto(_ image: UIImage) {
        videoQueue.async { [weak self] in
            guard let self = self else { return }
            let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
            let items = self.bridge.decodeStillImage(image, timestampMs: nowMs, autoAppend: true)
            if !items.isEmpty {
                for item in items {
                    self.historyStore.recordScan(item, timestampMs: Int64(nowMs))
                }
                DispatchQueue.main.async {
                    self.lockHaptic.impactOccurred()
                    self.latestDecoded = items.first
                    self.syncBufferUI()
                    self.historyRecords = self.historyStore.searchHistory("")
                }
            }
        }
    }

    func undo() {
        if bridge.undo() {
            subtleHaptic.impactOccurred()
            syncBufferUI()
        }
    }

    func redo() {
        if bridge.redo() {
            subtleHaptic.impactOccurred()
            syncBufferUI()
        }
    }

    func clear() {
        bridge.clear()
        syncBufferUI()
    }

    func applyManualEdit(_ text: String) {
        let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
        bridge.applyManualEdit(text, timestampMs: nowMs)
        persistAndRefreshUndoRedo()
    }

    func copyToClipboard() -> Int {
        let text = bridge.copyText()
        UIPasteboard.general.string = text
        lockHaptic.impactOccurred()
        return scanCount
    }

    func exportPayload(format: String) -> String {
        switch format {
        case "csv": return bridge.exportCsv()
        case "json": return bridge.exportJson()
        default: return bridge.copyText()
        }
    }

    func searchHistory(_ query: String) {
        historyRecords = historyStore.searchHistory(query)
    }

    private func syncBufferUI() {
        let text = bridge.copyText()
        let lines = text.isEmpty ? 0 : text.components(separatedBy: "\n").count
        scanText = text.isEmpty ? "" : text + "\n"
        scanCount = lines
        persistAndRefreshUndoRedo()
    }

    private func persistAndRefreshUndoRedo() {
        canUndo = bridge.canUndo()
        canRedo = bridge.canRedo()
        historyStore.saveActiveBuffer(bridge.copyText())
    }

    private func announceVoiceOver(_ text: String) {
        if UIAccessibility.isVoiceOverRunning {
            UIAccessibility.post(notification: .announcement, argument: text)
        }
    }

    private func configureSession() {
        session.beginConfiguration()
        session.sessionPreset = .hd1920x1080

        // Prefer multi-camera virtual device (supports automatic ultra-wide macro switching on Pro iPhones)
        guard let device = AVCaptureDevice.default(.builtInTripleCamera, for: .video, position: .back)
                ?? AVCaptureDevice.default(.builtInDualWideCamera, for: .video, position: .back)
                ?? AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input)
        else {
            session.commitConfiguration()
            return
        }
        session.addInput(input)
        activeDevice = device

        try? device.lockForConfiguration()
        let center = CGPoint(x: 0.5, y: 0.5)
        if device.isFocusPointOfInterestSupported {
            device.focusPointOfInterest = center
        }
        if device.isExposurePointOfInterestSupported {
            device.exposurePointOfInterest = center
        }
        if device.isFocusModeSupported(.continuousAutoFocus) {
            device.focusMode = .continuousAutoFocus
        }
        if device.isExposureModeSupported(.continuousAutoExposure) {
            device.exposureMode = .continuousAutoExposure
        }
        if device.isAutoFocusRangeRestrictionSupported {
            device.autoFocusRangeRestriction = .near
        }
        device.isSubjectAreaChangeMonitoringEnabled = true
        device.unlockForConfiguration()

        // Default portrait bounded scan region (overridden dynamically when viewfinder lays out)
        bridge.setScanRegion(x: 0.33, y: 0.07, width: 0.34, height: 0.86, laserAngleRad: Float.pi / 2.0)

        let output = AVCaptureVideoDataOutput()
        output.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: videoQueue)
        if session.canAddOutput(output) {
            session.addOutput(output)
        }
        session.commitConfiguration()
    }

    private func applyDirectives(_ report: ScanBroFrameReport) {
        guard let device = activeDevice else { return }
        try? device.lockForConfiguration()
        defer { device.unlockForConfiguration() }

        // Dynamic hardware AE/AF ROI centered on the tracked barcode
        if report.roi_valid != 0 {
            let pt = CGPoint(
                x: CGFloat(report.roi_x + report.roi_w * 0.5),
                y: CGFloat(report.roi_y + report.roi_h * 0.5)
            )
            if device.isExposurePointOfInterestSupported {
                device.exposurePointOfInterest = pt
            }
            if device.isFocusPointOfInterestSupported {
                device.focusPointOfInterest = pt
            }
        }

        // Anti-glare exposure bias & 2-frame alternating EV bracketing
        if report.bracket_alternate_ev != 0 {
            bracketToggle.toggle()
            let targetBias: Float = bracketToggle ? report.exposure_bias_ev : 0.0
            let clamped = max(device.minExposureTargetBias, min(device.maxExposureTargetBias, targetBias))
            device.setExposureTargetBias(clamped, completionHandler: nil)
        } else if report.exposure_bias_ev != 0.0 {
            let clamped = max(device.minExposureTargetBias, min(device.maxExposureTargetBias, report.exposure_bias_ev))
            device.setExposureTargetBias(clamped, completionHandler: nil)
        }

        // Refocus without permanently freezing continuousAutoFocus
        if report.trigger_focus_sweep != 0 {
            if device.isFocusPointOfInterestSupported {
                device.focusPointOfInterest = CGPoint(x: 0.5, y: 0.5)
            }
            if device.isFocusModeSupported(.continuousAutoFocus) {
                device.focusMode = .continuousAutoFocus
            }
        }

        // Adaptive low-glare torch control
        if report.torch_level >= 0.0 && device.hasTorch {
            if report.torch_level < 0.05 {
                device.torchMode = .off
            } else {
                try? device.setTorchModeOn(level: min(1.0, report.torch_level))
            }
        }
    }
}

extension CameraController: AVCaptureVideoDataOutputSampleBufferDelegate {
    func captureOutput(
        _ output: AVCaptureOutput,
        didOutput sampleBuffer: CMSampleBuffer,
        from connection: AVCaptureConnection
    ) {
        guard !isPausedInternal, let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else {
            return
        }
        let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
        let iso = activeDevice?.iso ?? 200.0
        let report = bridge.processPixelBuffer(pixelBuffer, timestampMs: nowMs, meanLuma: 0.5, iso: iso)
        if report.new_scans_appended > 0 {
            isPausedInternal = true
            bridge.setPaused(true)
            resetCameraAdjustments()
        } else {
            applyDirectives(report)
        }
        let snap = bridge.lastFrameSnapshot()

        let appendedText: String? = report.new_scans_appended > 0 ? bridge.copyText() : nil

        DispatchQueue.main.async {
            if let text = appendedText {
                self.isScanning = false
                self.snapshot = snap
                self.lockHaptic.impactOccurred()
                self.scanText = text.isEmpty ? "" : text + "\n"
                self.scanCount = snap.buffer.count
                self.canUndo = snap.buffer.can_undo
                self.canRedo = snap.buffer.can_redo
                self.historyStore.saveActiveBuffer(text)

                if let first = snap.results.first {
                    self.latestDecoded = first
                    self.historyStore.recordScan(first, timestampMs: Int64(nowMs))
                    self.historyRecords = self.historyStore.searchHistory("")
                    self.announceVoiceOver("Scanned \(first.symbology), \(first.payload)")
                }
            } else if self.isScanning {
                self.snapshot = snap
            }
        }
    }
}
