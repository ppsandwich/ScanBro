package dev.scanbro.app

import android.content.Context
import android.graphics.ImageFormat
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.hardware.camera2.*
import android.hardware.camera2.params.MeteringRectangle
import android.media.ImageReader
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.Surface
import android.view.WindowManager
import kotlin.math.PI
import kotlin.math.abs

/**
 * Exact camera buffer & display orientation geometry shared between the TextureView preview
 * transform, the Compose scan-box/AR overlay, hardware AF/AE metering, and Rust ROI cropping.
 */
data class CameraGeometry(
    val bufferWidth: Int = 1440,
    val bufferHeight: Int = 1080,
    val sensorOrientation: Int = 90,
    val displayRotation: Int = Surface.ROTATION_0
) {
    val displayDegrees: Int
        get() = when (displayRotation) {
            Surface.ROTATION_90 -> 90
            Surface.ROTATION_180 -> 180
            Surface.ROTATION_270 -> 270
            else -> 0
        }

    /** Clockwise degrees needed to rotate raw back-camera sensor coordinates to upright screen. */
    val relativeRotationDegrees: Int
        get() = (sensorOrientation - displayDegrees + 360) % 360
}

/** Normalized [0..1] sensor-space scan box + red laser-line orientation (radians). */
data class SensorScanRegion(
    val x: Float = 0.33f,
    val y: Float = 0.07f,
    val width: Float = 0.34f,
    val height: Float = 0.86f,
    val laserAngleRad: Float = (PI / 2.0).toFloat()
)

/**
 * Stage 1 Machine-Vision Android Camera2 Controller driven by Rust `CameraDirective`s.
 *
 * Features:
 * - Reliable continuous autofocus (`CONTROL_MODE_AUTO` + `CONTINUOUS_PICTURE` + AF/AE metering
 *   pinned to the bounded scan box) plus interactive tap-to-focus without ever freezing AF
 * - Matched 4:3 Preview + YUV_420_888 resolution selection from StreamConfigurationMap
 * - Zero-copy YUV_420_888 luma plane ingestion into `libscanbro_ffi.so`
 * - Exact sensor/display geometry callbacks for distortion-free TextureView & overlay alignment
 * - Anti-glare EV exposure bias & 2-frame alternating EV bracketing
 * - Adaptive low-glare torch control
 */
class Camera2Controller(
    private val context: Context,
    private val nativeSession: ScanBroNativeSession,
    private val onGeometryChanged: (CameraGeometry) -> Unit,
    private val onFrameUpdate: (
        snapshot: FrameSnapshot,
        newScans: Int,
        bufferText: String
    ) -> Unit
) {
    private val cameraManager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var imageReader: ImageReader? = null
    private var requestBuilder: CaptureRequest.Builder? = null
    private var activeSensorRect: Rect? = null
    private var aeCompRange: android.util.Range<Int>? = null
    private var aeStepEv: Float = 1f / 3f
    private var maxRegionsAf: Int = 0
    private var maxRegionsAe: Int = 0
    private var preferredAfMode: Int = CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
    private var supportsAutoAf: Boolean = false
    private var bracketToggle = false
    private var surfaceTexture: SurfaceTexture? = null
    private var previewSurface: Surface? = null
    private var currentCameraId: String? = null
    private var wideCameraId: String? = null
    private var macroCameraId: String? = null
    private var scanRegion = SensorScanRegion()
    private var resumeContinuousAfRunnable: Runnable? = null
    private var openGeneration: Int = 0
    private var isOpening: Boolean = false

    @Volatile
    private var isCameraActive: Boolean = false

    @Volatile
    var isPaused: Boolean = true

    @Volatile
    private var lastIso: Float = 200f

    @Volatile
    private var lastAfState: Int = CaptureResult.CONTROL_AF_STATE_INACTIVE

    private var lastFocusKickMs: Long = 0L

    private val thread = HandlerThread("ScanBroCamera2").apply { start() }
    private val handler = Handler(thread.looper)

    private val repeatingCaptureCallback = object : CameraCaptureSession.CaptureCallback() {
        override fun onCaptureCompleted(
            session: CameraCaptureSession,
            request: CaptureRequest,
            result: TotalCaptureResult
        ) {
            result.get(CaptureResult.SENSOR_SENSITIVITY)?.let { iso ->
                if (iso > 0) lastIso = iso.toFloat()
            }
            result.get(CaptureResult.CONTROL_AF_STATE)?.let { af ->
                lastAfState = af
            }
        }
    }

    init {
        probeBackCameras()
    }

    private fun probeBackCameras() {
        var bestMacroDist = 0f
        for (id in cameraManager.cameraIdList) {
            val chars = cameraManager.getCameraCharacteristics(id)
            if (chars.get(CameraCharacteristics.LENS_FACING) != CameraCharacteristics.LENS_FACING_BACK) {
                continue
            }
            val afModes = chars.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES) ?: IntArray(0)
            val hasAf = afModes.any {
                it == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE ||
                    it == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO ||
                    it == CaptureRequest.CONTROL_AF_MODE_AUTO
            }
            if (wideCameraId == null && hasAf) {
                wideCameraId = id
            }
            val minFocusDiopters = chars.get(CameraCharacteristics.LENS_INFO_MINIMUM_FOCUS_DISTANCE) ?: 0f
            if (hasAf && minFocusDiopters > bestMacroDist) {
                bestMacroDist = minFocusDiopters
                macroCameraId = id
            }
        }
        if (wideCameraId == null) {
            wideCameraId = cameraManager.cameraIdList.firstOrNull { id ->
                cameraManager.getCameraCharacteristics(id)
                    .get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK
            }
        }
    }

    fun start(st: SurfaceTexture) {
        surfaceTexture = st
        isCameraActive = true
        handler.post {
            if (!isCameraActive) return@post
            if (cameraDevice != null && captureSession != null) return@post
            if (isOpening) return@post
            val id = wideCameraId ?: cameraManager.cameraIdList.firstOrNull() ?: return@post
            openCamera(id, st)
        }
    }

    /** Releases Camera2 hardware cleanly on Activity.onPause without tearing down the HandlerThread. */
    fun pauseCamera() {
        isCameraActive = false
        isPaused = true
        handler.post {
            openGeneration++
            isOpening = false
            closeCameraOnly()
        }
    }

    /** Updates the bounded scan-box ROI for both Rust cropping and Camera2 AF/AE metering. */
    fun updateScanRegion(region: SensorScanRegion) {
        scanRegion = region
        nativeSession.setScanRegion(
            region.x,
            region.y,
            region.width,
            region.height,
            region.laserAngleRad
        )
        handler.post {
            applyScanBoxMetering(kickAf = false)
        }
    }

    /**
     * Trigger a clean hardware autofocus sweep on the bounded scan box (called when pressing
     * SCAN BARCODE or if AF appears stuck). Uses a brief AUTO sweep or CANCEL->CONTINUOUS
     * reset so continuous AF is NEVER permanently locked.
     */
    fun triggerRefocusOnScanBox() {
        handler.post {
            val cx = (scanRegion.x + scanRegion.width * 0.5f).coerceIn(0.1f, 0.9f)
            val cy = (scanRegion.y + scanRegion.height * 0.5f).coerceIn(0.1f, 0.9f)
            runOneShotFocusThenResumeContinuous(cx, cy, halfW = scanRegion.width * 0.45f, halfH = scanRegion.height * 0.45f)
        }
    }

    /** Kicks AF onto the scan box if the lens isn't already reporting locked/passive focus. */
    fun ensureFocusedOnScanBox() {
        val state = lastAfState
        val alreadyFocused = state == CaptureResult.CONTROL_AF_STATE_PASSIVE_FOCUSED ||
            state == CaptureResult.CONTROL_AF_STATE_FOCUSED_LOCKED
        if (!alreadyFocused) {
            triggerRefocusOnScanBox()
        }
    }

    /** Interactive tap-to-focus at a normalized raw sensor coordinate `(u, v)`. */
    fun focusAtSensorPoint(u: Float, v: Float) {
        handler.post {
            runOneShotFocusThenResumeContinuous(
                u.coerceIn(0.05f, 0.95f),
                v.coerceIn(0.05f, 0.95f),
                halfW = 0.10f,
                halfH = 0.10f
            )
        }
    }

    private fun runOneShotFocusThenResumeContinuous(
        cx: Float,
        cy: Float,
        halfW: Float,
        halfH: Float
    ) {
        val builder = requestBuilder ?: return
        val session = captureSession ?: return
        val now = System.currentTimeMillis()
        if (now - lastFocusKickMs < 350L) return
        lastFocusKickMs = now

        resumeContinuousAfRunnable?.let { handler.removeCallbacks(it) }

        val meterRect = buildMeteringRect(
            (cx - halfW).coerceIn(0f, 0.95f),
            (cy - halfH).coerceIn(0f, 0.95f),
            (halfW * 2f).coerceIn(0.08f, 1f),
            (halfH * 2f).coerceIn(0.08f, 1f)
        )

        try {
            builder.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
            if (meterRect != null) {
                if (maxRegionsAf > 0) builder.set(CaptureRequest.CONTROL_AF_REGIONS, arrayOf(meterRect))
                if (maxRegionsAe > 0) builder.set(CaptureRequest.CONTROL_AE_REGIONS, arrayOf(meterRect))
            }

            // 1. Cancel any stale AF lock first
            builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_CANCEL)
            session.capture(builder.build(), repeatingCaptureCallback, handler)

            if (supportsAutoAf) {
                // 2. Run an active one-shot AF_MODE_AUTO sweep so the lens physically focuses right now
                builder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_AUTO)
                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
                session.setRepeatingRequest(builder.build(), repeatingCaptureCallback, handler)

                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
                session.capture(builder.build(), repeatingCaptureCallback, handler)
                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)

                // 3. Smoothly return to continuous AF pinned to the scan box after 1.8s
                val resume = Runnable { applyScanBoxMetering(kickAf = true) }
                resumeContinuousAfRunnable = resume
                handler.postDelayed(resume, 1800L)
            } else {
                // Device only supports continuous AF: resume repeating immediately after CANCEL
                builder.set(CaptureRequest.CONTROL_AF_MODE, preferredAfMode)
                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
                session.setRepeatingRequest(builder.build(), repeatingCaptureCallback, handler)
            }
        } catch (_: Exception) {
        }
    }

    private fun applyScanBoxMetering(kickAf: Boolean) {
        val builder = requestBuilder ?: return
        val session = captureSession ?: return
        val meterRect = buildMeteringRect(
            scanRegion.x,
            scanRegion.y,
            scanRegion.width,
            scanRegion.height
        )
        try {
            builder.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
            builder.set(CaptureRequest.CONTROL_AF_MODE, preferredAfMode)
            if (meterRect != null) {
                if (maxRegionsAf > 0) builder.set(CaptureRequest.CONTROL_AF_REGIONS, arrayOf(meterRect))
                if (maxRegionsAe > 0) builder.set(CaptureRequest.CONTROL_AE_REGIONS, arrayOf(meterRect))
            }
            if (kickAf) {
                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_CANCEL)
                session.capture(builder.build(), repeatingCaptureCallback, handler)
            }
            builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
            session.setRepeatingRequest(builder.build(), repeatingCaptureCallback, handler)
        } catch (_: Exception) {
        }
    }

    private fun buildMeteringRect(nx: Float, ny: Float, nw: Float, nh: Float): MeteringRectangle? {
        val sensor = activeSensorRect ?: return null
        if (sensor.width() <= 4 || sensor.height() <= 4) return null
        val l = (sensor.left + nx * sensor.width()).toInt().coerceIn(sensor.left, sensor.right - 2)
        val t = (sensor.top + ny * sensor.height()).toInt().coerceIn(sensor.top, sensor.bottom - 2)
        val w = (nw * sensor.width()).toInt().coerceIn(2, sensor.right - l)
        val h = (nh * sensor.height()).toInt().coerceIn(2, sensor.bottom - t)
        return MeteringRectangle(l, t, w, h, MeteringRectangle.METERING_WEIGHT_MAX - 100)
    }

    private fun currentDisplayRotation(): Int {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                context.display?.let { return it.rotation }
            } catch (_: UnsupportedOperationException) {
            }
        }
        @Suppress("DEPRECATION")
        return (context.getSystemService(Context.WINDOW_SERVICE) as? WindowManager)
            ?.defaultDisplay?.rotation ?: Surface.ROTATION_0
    }

    private fun chooseOptimalSize(chars: CameraCharacteristics): Size {
        val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            ?: return Size(1440, 1080)
        val previewSizes = map.getOutputSizes(SurfaceTexture::class.java)?.toList().orEmpty()
        val yuvSizes = map.getOutputSizes(ImageFormat.YUV_420_888)?.toList().orEmpty()
        val yuvSet = yuvSizes.toSet()
        // Pick a size supported identically by BOTH preview and YUV ImageReader so their FOV matches 1:1
        val common = previewSizes.filter { it in yuvSet }.ifEmpty { previewSizes }

        val candidates = common
            .filter { it.width in 960..1920 && it.height in 720..1440 }
            .ifEmpty { common.filter { it.width >= 640 && it.height >= 480 } }
            .ifEmpty { listOf(Size(1280, 960)) }

        // Prefer 4:3 (~1.333) near 1440x1080 (minimal crop in split viewfinder + crisp 1D bars)
        return candidates.minByOrNull { sz ->
            val aspect = sz.width.toFloat() / sz.height.toFloat().coerceAtLeast(1f)
            val aspectPenalty = abs(aspect - (4f / 3f)) * 4.0f
            val pixelPenalty = abs((sz.width * sz.height) - 1_555_200) / 1_555_200f
            aspectPenalty + pixelPenalty
        } ?: Size(1280, 960)
    }

    private fun openCamera(cameraId: String, st: SurfaceTexture, retryCount: Int = 0) {
        if (!isCameraActive) return
        closeCameraOnly()
        val gen = ++openGeneration
        isOpening = true
        currentCameraId = cameraId
        val chars = cameraManager.getCameraCharacteristics(cameraId)
        activeSensorRect = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE)
        aeCompRange = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_RANGE)
        maxRegionsAf = chars.get(CameraCharacteristics.CONTROL_MAX_REGIONS_AF) ?: 0
        maxRegionsAe = chars.get(CameraCharacteristics.CONTROL_MAX_REGIONS_AE) ?: 0
        val step = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_STEP)
        if (step != null && step.denominator > 0) {
            aeStepEv = step.numerator.toFloat() / step.denominator.toFloat()
        }

        val afModes = chars.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES) ?: IntArray(0)
        supportsAutoAf = CaptureRequest.CONTROL_AF_MODE_AUTO in afModes
        preferredAfMode = when {
            CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE in afModes ->
                CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
            CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO in afModes ->
                CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO
            CaptureRequest.CONTROL_AF_MODE_AUTO in afModes ->
                CaptureRequest.CONTROL_AF_MODE_AUTO
            else -> CaptureRequest.CONTROL_AF_MODE_OFF
        }

        val chosenSize = chooseOptimalSize(chars)
        val sensorOrientation = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
        val displayRotation = currentDisplayRotation()

        st.setDefaultBufferSize(chosenSize.width, chosenSize.height)
        val surf = Surface(st)
        previewSurface = surf

        onGeometryChanged(
            CameraGeometry(
                bufferWidth = chosenSize.width,
                bufferHeight = chosenSize.height,
                sensorOrientation = sensorOrientation,
                displayRotation = displayRotation
            )
        )

        val reader = ImageReader.newInstance(
            chosenSize.width,
            chosenSize.height,
            ImageFormat.YUV_420_888,
            2
        )
        imageReader = reader

        reader.setOnImageAvailableListener({ r ->
            val image = r.acquireLatestImage() ?: return@setOnImageAvailableListener
            try {
                if (!isPaused) {
                    val yPlane = image.planes[0]
                    val report = nativeSession.processLumaPlane(
                        lumaBuffer = yPlane.buffer,
                        width = image.width,
                        height = image.height,
                        rowStride = yPlane.rowStride,
                        timestampMs = System.currentTimeMillis(),
                        meanLuma = 0.5f,
                        iso = lastIso
                    )
                    if (report.newScansAppended > 0) {
                        // Stop immediately on the camera thread once one barcode is identified
                        isPaused = true
                        nativeSession.setPaused(true)
                        resetCameraAdjustments()
                    } else {
                        applyDirectives(report)
                    }
                    val snapshot = nativeSession.lastFrameSnapshot()
                    val copy = if (report.newScansAppended > 0) {
                        val c = nativeSession.copyText()
                        if (c.isEmpty()) "" else "$c\n"
                    } else {
                        ""
                    }
                    onFrameUpdate(snapshot, report.newScansAppended, copy)
                }
            } finally {
                image.close()
            }
        }, handler)

        @Suppress("MissingPermission")
        try {
            cameraManager.openCamera(cameraId, object : CameraDevice.StateCallback() {
                override fun onOpened(camera: CameraDevice) {
                    isOpening = false
                    if (!isCameraActive || gen != openGeneration) {
                        camera.close()
                        return
                    }
                    cameraDevice = camera
                    val builder = try {
                        camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                            addTarget(surf)
                            addTarget(reader.surface)
                            set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
                            set(CaptureRequest.CONTROL_AF_MODE, preferredAfMode)
                            set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
                            set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                            set(CaptureRequest.CONTROL_AWB_MODE, CaptureRequest.CONTROL_AWB_MODE_AUTO)
                            buildMeteringRect(
                                scanRegion.x,
                                scanRegion.y,
                                scanRegion.width,
                                scanRegion.height
                            )?.let { meter ->
                                if (maxRegionsAf > 0) set(CaptureRequest.CONTROL_AF_REGIONS, arrayOf(meter))
                                if (maxRegionsAe > 0) set(CaptureRequest.CONTROL_AE_REGIONS, arrayOf(meter))
                            }
                        }
                    } catch (_: Exception) {
                        closeCameraOnly()
                        return
                    }
                    requestBuilder = builder

                    @Suppress("DEPRECATION")
                    try {
                        camera.createCaptureSession(
                            listOf(surf, reader.surface),
                            object : CameraCaptureSession.StateCallback() {
                                override fun onConfigured(session: CameraCaptureSession) {
                                    if (!isCameraActive || gen != openGeneration || cameraDevice == null) {
                                        session.close()
                                        return
                                    }
                                    captureSession = session
                                    try {
                                        session.setRepeatingRequest(
                                            builder.build(),
                                            repeatingCaptureCallback,
                                            handler
                                        )
                                    } catch (_: Exception) {
                                    }
                                }

                                override fun onConfigureFailed(session: CameraCaptureSession) {
                                    closeCameraOnly()
                                }
                            },
                            handler
                        )
                    } catch (_: Exception) {
                        closeCameraOnly()
                    }
                }

                override fun onDisconnected(camera: CameraDevice) {
                    isOpening = false
                    if (cameraDevice === camera) {
                        closeCameraOnly()
                    } else {
                        camera.close()
                    }
                }

                override fun onError(camera: CameraDevice, error: Int) {
                    isOpening = false
                    if (cameraDevice === camera) {
                        closeCameraOnly()
                    } else {
                        camera.close()
                    }
                    // Retry once shortly if woken from sleep while lockscreen still holds camera
                    if (isCameraActive && gen == openGeneration && retryCount < 2) {
                        handler.postDelayed({
                            val activeSt = surfaceTexture
                            if (isCameraActive && activeSt != null && cameraDevice == null && !isOpening) {
                                openCamera(cameraId, activeSt, retryCount + 1)
                            }
                        }, 350L)
                    }
                }
            }, handler)
        } catch (_: Exception) {
            isOpening = false
            closeCameraOnly()
            if (isCameraActive && gen == openGeneration && retryCount < 2) {
                handler.postDelayed({
                    val activeSt = surfaceTexture
                    if (isCameraActive && activeSt != null && cameraDevice == null && !isOpening) {
                        openCamera(cameraId, activeSt, retryCount + 1)
                    }
                }, 350L)
            }
        }
    }

    private fun applyDirectives(report: ScanBroNativeSession.FrameReport) {
        // Intelligent physical macro lens switch when supported (only AF-capable macro cameras)
        if (report.preferMacroLens == 1 && macroCameraId != null && macroCameraId != currentCameraId) {
            surfaceTexture?.let { st ->
                handler.post { openCamera(macroCameraId!!, st) }
                return
            }
        } else if (report.preferMacroLens == -1 && wideCameraId != null && wideCameraId != currentCameraId) {
            surfaceTexture?.let { st ->
                handler.post { openCamera(wideCameraId!!, st) }
                return
            }
        }

        val builder = requestBuilder ?: return
        val session = captureSession ?: return
        var dirty = false

        // Anti-glare AE compensation & 2-frame alternating EV bracketing
        val range = aeCompRange
        if (range != null && aeStepEv > 0.01f) {
            if (report.bracketAlternateEv) {
                bracketToggle = !bracketToggle
                val targetEv = if (bracketToggle) report.exposureBiasEv else 0f
                val steps = (targetEv / aeStepEv).toInt().coerceIn(range.lower, range.upper)
                builder.set(CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION, steps)
                dirty = true
            } else if (report.exposureBiasEv != 0f) {
                val steps = (report.exposureBiasEv / aeStepEv).toInt().coerceIn(range.lower, range.upper)
                builder.set(CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION, steps)
                dirty = true
            }
        }

        // Adaptive low-glare torch toggle
        if (report.torchLevel >= 0f) {
            val flashMode = if (report.torchLevel >= 0.05f) {
                CaptureRequest.FLASH_MODE_TORCH
            } else {
                CaptureRequest.FLASH_MODE_OFF
            }
            builder.set(CaptureRequest.FLASH_MODE, flashMode)
            dirty = true
        }

        // Anti-hunt throttled refocus sweep (NEVER permanently locks CONTINUOUS_PICTURE!)
        if (report.triggerFocusSweep) {
            triggerRefocusOnScanBox()
            return
        }

        if (dirty) {
            try {
                session.setRepeatingRequest(builder.build(), repeatingCaptureCallback, handler)
            } catch (_: CameraAccessException) {
            }
        }
    }

    fun resetCameraAdjustments() {
        handler.post {
            val builder = requestBuilder ?: return@post
            val session = captureSession ?: return@post
            try {
                builder.set(CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION, 0)
                builder.set(CaptureRequest.FLASH_MODE, CaptureRequest.FLASH_MODE_OFF)
                builder.set(CaptureRequest.CONTROL_AF_MODE, preferredAfMode)
                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
                session.setRepeatingRequest(builder.build(), repeatingCaptureCallback, handler)
            } catch (_: Exception) {
            }
        }
    }

    private fun closeCameraOnly() {
        resumeContinuousAfRunnable?.let { handler.removeCallbacks(it) }
        resumeContinuousAfRunnable = null
        try {
            captureSession?.close()
        } catch (_: Exception) {
        }
        captureSession = null
        try {
            cameraDevice?.close()
        } catch (_: Exception) {
        }
        cameraDevice = null
        try {
            imageReader?.close()
        } catch (_: Exception) {
        }
        imageReader = null
        try {
            previewSurface?.release()
        } catch (_: Exception) {
        }
        previewSurface = null
    }

    fun stop() {
        isCameraActive = false
        isPaused = true
        handler.post {
            openGeneration++
            isOpening = false
            closeCameraOnly()
        }
        thread.quitSafely()
    }
}
