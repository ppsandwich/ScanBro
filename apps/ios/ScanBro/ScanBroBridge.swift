import CoreGraphics
import CoreVideo
import Foundation
import ScanBroFFI
import UIKit

struct Gs1Field: Codable, Hashable, Identifiable {
    var id: String { "\(ai)-\(value)" }
    let ai: String
    let label: String
    let value: String
}

struct DecodedItem: Codable, Hashable, Identifiable {
    var id: String { "\(symbology)-\(payload)" }
    let payload: String
    let symbology: String
    let tier: String
    let confidence: Float
    let polygon: [[Float]]
    let grade: String
    let x_dim_px: Float
    let latency_us: UInt64
    let frames_fused: Int
    let gs1: [Gs1Field]
}

struct ObbOverlay: Codable, Hashable {
    let angle: Float
    let coherence: Float
    let corners: [[Float]]
}

struct XRaySnapshot: Codable, Hashable {
    let waveform: [Float]
    let blur_sigma_px: Float
    let glare_ratio: Float
    let x_dim_px: Float
    let tier: String
    let grade: String
    let latency_us: UInt64
}

struct BufferStateJson: Codable, Hashable {
    let count: Int
    let can_undo: Bool
    let can_redo: Bool
    let paused: Bool
}

struct FrameSnapshot: Codable {
    let results: [DecodedItem]
    let obbs: [ObbOverlay]
    let coaching_cue: String?
    let xray: XRaySnapshot?
    let buffer: BufferStateJson

    static let empty = FrameSnapshot(
        results: [],
        obbs: [],
        coaching_cue: nil,
        xray: nil,
        buffer: BufferStateJson(count: 0, can_undo: false, can_redo: false, paused: false)
    )
}

/// Safe Swift wrapper around the zero-copy Rust `scanbro-ffi` C-ABI (`scanbro.h`).
public final class ScanBroSessionBridge {
    private var handle: OpaquePointer?
    private let decoder = JSONDecoder()

    public init() {
        self.handle = scanbro_session_create()
    }

    deinit {
        if let h = handle {
            scanbro_session_destroy(h)
        }
    }

    public func setXRayEnabled(_ enabled: Bool) {
        guard let h = handle else { return }
        scanbro_set_xray_enabled(h, enabled ? 1 : 0)
    }

    /// `policy`: `0` = HoldLockWithCooldown, `1` = UniqueOnly, `2` = PauseAfterEachScan.
    public func setDedupPolicy(_ policy: UInt8, cooldownMs: UInt64 = 1500) {
        guard let h = handle else { return }
        scanbro_set_dedup_policy(h, policy, cooldownMs)
    }

    public func setPaused(_ paused: Bool) {
        guard let h = handle else { return }
        scanbro_set_paused(h, paused ? 1 : 0)
    }

    public func setPickMode(_ tapToPick: Bool) {
        guard let h = handle else { return }
        scanbro_set_pick_mode(h, tapToPick ? 1 : 0)
    }

    public func setCrosshairMode(_ enabled: Bool) {
        guard let h = handle else { return }
        scanbro_set_crosshair_mode(h, enabled ? 1 : 0)
    }

    public func setScanRegion(x: Float, y: Float, width: Float, height: Float, laserAngleRad: Float) {
        guard let h = handle else { return }
        scanbro_set_scan_region(h, x, y, width, height, laserAngleRad)
    }

    /// Process a zero-copy native `CVPixelBuffer` luma (Y) plane directly in Rust `scanbro-core`.
    public func processPixelBuffer(
        _ pixelBuffer: CVPixelBuffer,
        timestampMs: UInt64,
        meanLuma: Float,
        iso: Float
    ) -> ScanBroFrameReport {
        guard let h = handle else { return ScanBroFrameReport() }
        CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }

        let planeIndex = 0
        guard let basePtr = CVPixelBufferGetBaseAddressOfPlane(pixelBuffer, planeIndex) else {
            return ScanBroFrameReport()
        }
        let width = UInt32(CVPixelBufferGetWidthOfPlane(pixelBuffer, planeIndex))
        let height = UInt32(CVPixelBufferGetHeightOfPlane(pixelBuffer, planeIndex))
        let stride = CVPixelBufferGetBytesPerRowOfPlane(pixelBuffer, planeIndex)
        let lumaPtr = basePtr.assumingMemoryBound(to: UInt8.self)

        return scanbro_process_luma_frame(
            h, lumaPtr, width, height, stride, timestampMs, meanLuma, iso
        )
    }

    /// Photo / Gallery Rescue Mode: renders a `UIImage` to packed RGB and runs unconstrained Rust rescue.
    func decodeStillImage(_ image: UIImage, timestampMs: UInt64, autoAppend: Bool) -> [DecodedItem] {
        guard let h = handle, let cgImage = image.cgImage else { return [] }
        let width = cgImage.width
        let height = cgImage.height
        let rgbaBytesPerRow = width * 4
        var rgba = [UInt8](repeating: 0, count: rgbaBytesPerRow * height)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: &rgba,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: rgbaBytesPerRow,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ) else {
            return []
        }
        ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: width, height: height))

        var rgb = [UInt8](repeating: 0, count: width * height * 3)
        for i in 0..<(width * height) {
            rgb[i * 3] = rgba[i * 4]
            rgb[i * 3 + 1] = rgba[i * 4 + 1]
            rgb[i * 3 + 2] = rgba[i * 4 + 2]
        }

        let jsonStr: String = rgb.withUnsafeBufferPointer { buf in
            guard let ptr = scanbro_decode_still_rgb(
                h, buf.baseAddress, UInt32(width), UInt32(height), width * 3, timestampMs, autoAppend ? 1 : 0
            ) else {
                return "[]"
            }
            defer { scanbro_string_free(ptr) }
            return String(cString: ptr)
        }
        guard let data = jsonStr.data(using: .utf8) else { return [] }
        return (try? decoder.decode([DecodedItem].self, from: data)) ?? []
    }

    func lastFrameSnapshot() -> FrameSnapshot {
        guard let h = handle, let ptr = scanbro_last_frame_json(h) else {
            return .empty
        }
        defer { scanbro_string_free(ptr) }
        let jsonStr = String(cString: ptr)
        guard let data = jsonStr.data(using: .utf8),
              let parsed = try? decoder.decode(FrameSnapshot.self, from: data)
        else {
            return .empty
        }
        return parsed
    }

    @discardableResult
    public func appendManual(payload: String, symbology: String, timestampMs: UInt64) -> Bool {
        guard let h = handle else { return false }
        return payload.withCString { pStr in
            symbology.withCString { sStr in
                scanbro_buffer_append_manual(h, pStr, sStr, timestampMs) != 0
            }
        }
    }

    @discardableResult
    public func undo() -> Bool {
        guard let h = handle else { return false }
        return scanbro_buffer_undo(h) != 0
    }

    @discardableResult
    public func redo() -> Bool {
        guard let h = handle else { return false }
        return scanbro_buffer_redo(h) != 0
    }

    public func canUndo() -> Bool {
        guard let h = handle else { return false }
        return scanbro_buffer_can_undo(h) != 0
    }

    public func canRedo() -> Bool {
        guard let h = handle else { return false }
        return scanbro_buffer_can_redo(h) != 0
    }

    public func clear() {
        guard let h = handle else { return }
        scanbro_buffer_clear(h)
    }

    public func applyManualEdit(_ text: String, timestampMs: UInt64) {
        guard let h = handle else { return }
        text.withCString { cstr in
            scanbro_buffer_apply_manual_edit(h, cstr, timestampMs)
        }
    }

    public func copyText() -> String {
        guard let h = handle, let ptr = scanbro_buffer_copy_text(h) else { return "" }
        defer { scanbro_string_free(ptr) }
        return String(cString: ptr)
    }

    public func exportCsv() -> String {
        guard let h = handle, let ptr = scanbro_buffer_export_csv(h) else { return "" }
        defer { scanbro_string_free(ptr) }
        return String(cString: ptr)
    }

    public func exportJson() -> String {
        guard let h = handle, let ptr = scanbro_buffer_export_json(h) else { return "[]" }
        defer { scanbro_string_free(ptr) }
        return String(cString: ptr)
    }
}
