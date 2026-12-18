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
import kotlin.math.abs

/**
 * Exact camera buffer & display orientation geometry shared between the TextureView preview
 * transform and the Compose AR polygon overlay so preview pixels and overlays align 1:1.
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

/**
 * Stage 1 Machine-Vision Android Camera2 Controller driven by Rust `CameraDirective`s.
 *
 * Features:
 * - Matched 4:3 / common Preview + YUV_420_888 resolution selection from StreamConfigurationMap
 * - Zero-copy YUV_420_888 luma plane ingestion into `libscanbro_ffi.so`
 * - Exact sensor/display geometry callbacks for distortion-free TextureView & AR polygon alignment
 * - Dynamic hardware AE/AF ROI metering mapped onto `SENSOR_INFO_ACTIVE_ARRAY_SIZE`
 * - Anti-glare EV exposure bias & 2-frame alternating EV bracketing
 * - Throttled one-shot AF sweep to escape CAF hunting
 * - Physical macro-capable back lens discovery via `LENS_INFO_MINIMUM_FOCUS_DISTANCE`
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
    private var bracketToggle = false
    private var surfaceTexture: SurfaceTexture? = null
    private var previewSurface: Surface? = null
    private var currentCameraId: String? = null
    private var wideCameraId: String? = null
    private var macroCameraId: String? = null

    @Volatile
    var isPaused: Boolean = true

    private val thread = HandlerThread("ScanBroCamera2").apply { start() }
    private val handler = Handler(thread.looper)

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
            if (wideCameraId == null) {
                wideCameraId = id
            }
            // Larger minimum focus distance (in diopters = 1/meters) means closer macro focus capability
            val minFocusDiopters = chars.get(CameraCharacteristics.LENS_INFO_MINIMUM_FOCUS_DISTANCE) ?: 0f
            if (minFocusDiopters > bestMacroDist) {
                bestMacroDist = minFocusDiopters
                macroCameraId = id
            }
        }
    }

    fun start(st: SurfaceTexture) {
        surfaceTexture = st
        val id = wideCameraId ?: cameraManager.cameraIdList.firstOrNull() ?: return
        openCamera(id, st)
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

    private fun openCamera(cameraId: String, st: SurfaceTexture) {
        closeCameraOnly()
        currentCameraId = cameraId
        val chars = cameraManager.getCameraCharacteristics(cameraId)
        activeSensorRect = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE)
        aeCompRange = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_RANGE)
        val step = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_STEP)
        if (step != null && step.denominator > 0) {
            aeStepEv = step.numerator.toFloat() / step.denominator.toFloat()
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
                        iso = 200f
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
        cameraManager.openCamera(cameraId, object : CameraDevice.StateCallback() {
            override fun onOpened(camera: CameraDevice) {
                cameraDevice = camera
                val builder = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                    addTarget(surf)
                    addTarget(reader.surface)
                    set(
                        CaptureRequest.CONTROL_AF_MODE,
                        CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
                    )
                    set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                }
                requestBuilder = builder

                @Suppress("DEPRECATION")
                camera.createCaptureSession(
                    listOf(surf, reader.surface),
                    object : CameraCaptureSession.StateCallback() {
                        override fun onConfigured(session: CameraCaptureSession) {
                            captureSession = session
                            try {
                                session.setRepeatingRequest(builder.build(), null, handler)
                            } catch (_: CameraAccessException) {
                            }
                        }

                        override fun onConfigureFailed(session: CameraCaptureSession) {}
                    },
                    handler
                )
            }

            override fun onDisconnected(camera: CameraDevice) {
                camera.close()
                cameraDevice = null
            }

            override fun onError(camera: CameraDevice, error: Int) {
                camera.close()
                cameraDevice = null
            }
        }, handler)
    }

    private fun applyDirectives(report: ScanBroNativeSession.FrameReport) {
        // Intelligent physical macro lens switch when supported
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

        // Targeted Hardware AE/AF ROI on tracked barcode (already in raw sensor coordinates)
        if (report.roiValid) {
            activeSensorRect?.let { sensor ->
                val l = (sensor.left + report.roiX * sensor.width()).toInt().coerceIn(sensor.left, sensor.right - 2)
                val t = (sensor.top + report.roiY * sensor.height()).toInt().coerceIn(sensor.top, sensor.bottom - 2)
                val r = (l + report.roiW * sensor.width()).toInt().coerceIn(l + 1, sensor.right)
                val b = (t + report.roiH * sensor.height()).toInt().coerceIn(t + 1, sensor.bottom)
                val rect = arrayOf(MeteringRectangle(l, t, r - l, b - t, MeteringRectangle.METERING_WEIGHT_MAX - 100))
                builder.set(CaptureRequest.CONTROL_AE_REGIONS, rect)
                builder.set(CaptureRequest.CONTROL_AF_REGIONS, rect)
                dirty = true
            }
        }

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

        // Anti-hunt throttled one-shot focus sweep
        if (report.triggerFocusSweep) {
            try {
                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
                session.capture(builder.build(), null, handler)
                builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
                dirty = true
            } catch (_: CameraAccessException) {
            }
        }

        if (dirty) {
            try {
                session.setRepeatingRequest(builder.build(), null, handler)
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
                session.setRepeatingRequest(builder.build(), null, handler)
            } catch (_: Exception) {
            }
        }
    }

    private fun closeCameraOnly() {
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
        closeCameraOnly()
        thread.quitSafely()
    }
}
