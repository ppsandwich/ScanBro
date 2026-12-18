package dev.scanbro.app

import org.json.JSONArray
import org.json.JSONObject
import java.nio.ByteBuffer

data class NormPoint(val x: Float, val y: Float)

data class Gs1Field(val ai: String, val label: String, val value: String)

data class DecodedItem(
    val payload: String,
    val symbology: String,
    val tier: String,
    val confidence: Float,
    val polygon: List<NormPoint>,
    val grade: String,
    val xDimPx: Float,
    val latencyUs: Long,
    val framesFused: Int,
    val gs1: List<Gs1Field>
)

data class ObbOverlay(
    val angle: Float,
    val coherence: Float,
    val corners: List<NormPoint>
)

data class XRaySnapshot(
    val waveform: List<Float>,
    val blurSigmaPx: Float,
    val glareRatio: Float,
    val xDimPx: Float,
    val tier: String,
    val grade: String,
    val latencyUs: Long
)

data class FrameSnapshot(
    val results: List<DecodedItem> = emptyList(),
    val obbs: List<ObbOverlay> = emptyList(),
    val coachingCue: String? = null,
    val xray: XRaySnapshot? = null,
    val count: Int = 0,
    val canUndo: Boolean = false,
    val canRedo: Boolean = false,
    val paused: Boolean = false
)

/**
 * Native JNI bridge binding Android Camera2 YUV_420_888 luma planes directly to `libscanbro_ffi.so`
 * with zero pixel copies, matching `crates/scanbro-ffi/src/android_jni.rs` 1-to-1.
 */
class ScanBroNativeSession : AutoCloseable {
    companion object {
        init {
            System.loadLibrary("scanbro_ffi")
        }

        const val DEDUP_HOLD_LOCK = 0
        const val DEDUP_UNIQUE_ONLY = 1
        const val DEDUP_PAUSE_AFTER_SCAN = 2
    }

    private var nativeHandle: Long = nativeCreate()

    data class FrameReport(
        val newScansAppended: Int,
        val totalScans: Int,
        val candidateObbCount: Int,
        val exposureBiasEv: Float,
        val bracketAlternateEv: Boolean,
        val triggerFocusSweep: Boolean,
        val preferMacroLens: Int,
        val torchLevel: Float,
        val requestHighResCrop: Boolean,
        val roiValid: Boolean,
        val roiX: Float,
        val roiY: Float,
        val roiW: Float,
        val roiH: Float
    )

    fun processLumaPlane(
        lumaBuffer: ByteBuffer,
        width: Int,
        height: Int,
        rowStride: Int,
        timestampMs: Long,
        meanLuma: Float,
        iso: Float
    ): FrameReport {
        val raw = nativeProcessLuma(
            nativeHandle,
            lumaBuffer,
            width,
            height,
            rowStride,
            timestampMs,
            meanLuma,
            iso
        )
        return FrameReport(
            newScansAppended = raw[0].toInt(),
            totalScans = raw[1].toInt(),
            candidateObbCount = raw[2].toInt(),
            exposureBiasEv = raw[3],
            bracketAlternateEv = raw[4] > 0.5f,
            triggerFocusSweep = raw[5] > 0.5f,
            preferMacroLens = raw[6].toInt(),
            torchLevel = raw[7],
            requestHighResCrop = raw[8] > 0.5f,
            roiValid = raw[9] > 0.5f,
            roiX = raw[10],
            roiY = raw[11],
            roiW = raw[12],
            roiH = raw[13]
        )
    }

    fun decodeStillRgb(
        rgbBuffer: ByteBuffer,
        width: Int,
        height: Int,
        rgbStride: Int,
        timestampMs: Long,
        autoAppend: Boolean
    ): List<DecodedItem> {
        val json = nativeDecodeStillRgb(
            nativeHandle,
            rgbBuffer,
            width,
            height,
            rgbStride,
            timestampMs,
            autoAppend
        )
        return parseResultsArray(JSONArray(json))
    }

    fun lastFrameSnapshot(): FrameSnapshot {
        val json = nativeLastFrameJson(nativeHandle)
        return parseFrameSnapshot(json)
    }

    fun setXRayEnabled(enabled: Boolean) = nativeSetXRayEnabled(nativeHandle, enabled)
    fun setDedupPolicy(policy: Int, cooldownMs: Long = 1500L) =
        nativeSetDedupPolicy(nativeHandle, policy, cooldownMs)
    fun setPaused(paused: Boolean) = nativeSetPaused(nativeHandle, paused)
    fun setPickMode(tapToPick: Boolean) = nativeSetPickMode(nativeHandle, tapToPick)
    fun setCrosshairMode(enabled: Boolean) = nativeSetCrosshairMode(nativeHandle, enabled)
    fun setScanRegion(x: Float, y: Float, width: Float, height: Float, laserAngleRad: Float) =
        nativeSetScanRegion(nativeHandle, x, y, width, height, laserAngleRad)
    fun appendManual(payload: String, symbology: String, timestampMs: Long): Boolean =
        nativeAppendManual(nativeHandle, payload, symbology, timestampMs)

    fun undo(): Boolean = nativeUndo(nativeHandle)
    fun redo(): Boolean = nativeRedo(nativeHandle)
    fun canUndo(): Boolean = nativeCanUndo(nativeHandle)
    fun canRedo(): Boolean = nativeCanRedo(nativeHandle)
    fun clear() = nativeClear(nativeHandle)
    fun applyManualEdit(text: String, timestampMs: Long) =
        nativeApplyManualEdit(nativeHandle, text, timestampMs)
    fun copyText(): String = nativeCopyText(nativeHandle)
    fun exportCsv(): String = nativeExportCsv(nativeHandle)
    fun exportJson(): String = nativeExportJson(nativeHandle)

    override fun close() {
        if (nativeHandle != 0L) {
            nativeDestroy(nativeHandle)
            nativeHandle = 0L
        }
    }

    private fun parseFrameSnapshot(raw: String): FrameSnapshot {
        return try {
            val root = JSONObject(raw)
            val results = root.optJSONArray("results")?.let { parseResultsArray(it) } ?: emptyList()
            val obbsArr = root.optJSONArray("obbs")
            val obbs = buildList {
                if (obbsArr != null) {
                    for (i in 0 until obbsArr.length()) {
                        val o = obbsArr.getJSONObject(i)
                        add(
                            ObbOverlay(
                                angle = o.optDouble("angle", 0.0).toFloat(),
                                coherence = o.optDouble("coherence", 0.0).toFloat(),
                                corners = parsePoints(o.optJSONArray("corners"))
                            )
                        )
                    }
                }
            }
            val cue = if (root.isNull("coaching_cue")) null else root.optString("coaching_cue", "").ifEmpty { null }
            val xray = if (root.isNull("xray")) null else root.optJSONObject("xray")?.let { x ->
                val wfArr = x.optJSONArray("waveform")
                val wf = buildList {
                    if (wfArr != null) {
                        for (i in 0 until wfArr.length()) {
                            add(wfArr.optDouble(i, 0.5).toFloat())
                        }
                    }
                }
                XRaySnapshot(
                    waveform = wf,
                    blurSigmaPx = x.optDouble("blur_sigma_px", 0.0).toFloat(),
                    glareRatio = x.optDouble("glare_ratio", 0.0).toFloat(),
                    xDimPx = x.optDouble("x_dim_px", 0.0).toFloat(),
                    tier = x.optString("tier", ""),
                    grade = x.optString("grade", ""),
                    latencyUs = x.optLong("latency_us", 0L)
                )
            }
            val buf = root.optJSONObject("buffer")
            FrameSnapshot(
                results = results,
                obbs = obbs,
                coachingCue = cue,
                xray = xray,
                count = buf?.optInt("count", 0) ?: 0,
                canUndo = buf?.optBoolean("can_undo", false) ?: false,
                canRedo = buf?.optBoolean("can_redo", false) ?: false,
                paused = buf?.optBoolean("paused", false) ?: false
            )
        } catch (_: Exception) {
            FrameSnapshot()
        }
    }

    private fun parseResultsArray(arr: JSONArray): List<DecodedItem> = buildList {
        for (i in 0 until arr.length()) {
            val o = arr.getJSONObject(i)
            val gs1Arr = o.optJSONArray("gs1")
            val gs1 = buildList {
                if (gs1Arr != null) {
                    for (j in 0 until gs1Arr.length()) {
                        val g = gs1Arr.getJSONObject(j)
                        add(Gs1Field(g.optString("ai"), g.optString("label"), g.optString("value")))
                    }
                }
            }
            add(
                DecodedItem(
                    payload = o.optString("payload"),
                    symbology = o.optString("symbology"),
                    tier = o.optString("tier"),
                    confidence = o.optDouble("confidence", 0.0).toFloat(),
                    polygon = parsePoints(o.optJSONArray("polygon")),
                    grade = o.optString("grade", ""),
                    xDimPx = o.optDouble("x_dim_px", 0.0).toFloat(),
                    latencyUs = o.optLong("latency_us", 0L),
                    framesFused = o.optInt("frames_fused", 1),
                    gs1 = gs1
                )
            )
        }
    }

    private fun parsePoints(arr: JSONArray?): List<NormPoint> = buildList {
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val pt = arr.optJSONArray(i) ?: continue
                add(NormPoint(pt.optDouble(0, 0.0).toFloat(), pt.optDouble(1, 0.0).toFloat()))
            }
        }
    }

    private external fun nativeCreate(): Long
    private external fun nativeDestroy(handle: Long)
    private external fun nativeProcessLuma(
        handle: Long,
        lumaBuffer: ByteBuffer,
        width: Int,
        height: Int,
        rowStride: Int,
        timestampMs: Long,
        meanLuma: Float,
        iso: Float
    ): FloatArray

    private external fun nativeDecodeStillRgb(
        handle: Long,
        rgbBuffer: ByteBuffer,
        width: Int,
        height: Int,
        rgbStride: Int,
        timestampMs: Long,
        autoAppend: Boolean
    ): String

    private external fun nativeLastFrameJson(handle: Long): String
    private external fun nativeSetXRayEnabled(handle: Long, enabled: Boolean)
    private external fun nativeSetDedupPolicy(handle: Long, policy: Int, cooldownMs: Long)
    private external fun nativeSetPaused(handle: Long, paused: Boolean)
    private external fun nativeSetPickMode(handle: Long, tapToPick: Boolean)
    private external fun nativeSetCrosshairMode(handle: Long, enabled: Boolean)
    private external fun nativeSetScanRegion(
        handle: Long,
        x: Float,
        y: Float,
        width: Float,
        height: Float,
        laserAngleRad: Float
    )
    private external fun nativeAppendManual(
        handle: Long,
        payload: String,
        symbology: String,
        timestampMs: Long
    ): Boolean

    private external fun nativeUndo(handle: Long): Boolean
    private external fun nativeRedo(handle: Long): Boolean
    private external fun nativeCanUndo(handle: Long): Boolean
    private external fun nativeCanRedo(handle: Long): Boolean
    private external fun nativeClear(handle: Long)
    private external fun nativeApplyManualEdit(handle: Long, text: String, timestampMs: Long)
    private external fun nativeCopyText(handle: Long): String
    private external fun nativeExportCsv(handle: Long): String
    private external fun nativeExportJson(handle: Long): String
}
