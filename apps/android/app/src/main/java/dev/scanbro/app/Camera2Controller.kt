package dev.scanbro.app

import android.content.Context
import android.graphics.ImageFormat
import android.graphics.Rect
import android.hardware.camera2.*
import android.hardware.camera2.params.MeteringRectangle
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface

/**
 * Stage 1 Machine-Vision Android Camera2 Controller driven by Rust `CameraDirective`s.
 *
 * Features:
 * - Zero-copy YUV_420_888 luma plane ingestion into `libscanbro_ffi.so`
 * - Dynamic hardware AE/AF ROI metering mapped onto `SENSOR_INFO_ACTIVE_ARRAY_SIZE`
 * - Anti-glare EV exposure bias & 2-frame alternating EV bracketing
 * - Throttled one-shot AF sweep to escape CAF hunting
 * - Physical macro-capable back lens discovery via `LENS_INFO_MINIMUM_FOCUS_DISTANCE`
 * - Adaptive low-glare torch control
 */
class Camera2Controller(
    private val context: Context,
    private val nativeSession: ScanBroNativeSession,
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
    private var lastSurface: Surface? = null
    private var currentCameraId: String? = null
    private var wideCameraId: String? = null
    private var macroCameraId: String? = null

    @Volatile
    var isPaused: Boolean = false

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

    fun start(previewSurface: Surface, width: Int = 1920, height: Int = 1080) {
        lastSurface = previewSurface
        val id = wideCameraId ?: cameraManager.cameraIdList.firstOrNull() ?: return
        openCamera(id, previewSurface, width, height)
    }

    private fun openCamera(cameraId: String, previewSurface: Surface, width: Int, height: Int) {
        closeCameraOnly()
        currentCameraId = cameraId
        val chars = cameraManager.getCameraCharacteristics(cameraId)
        activeSensorRect = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE)
        aeCompRange = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_RANGE)
        val step = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_STEP)
        if (step != null && step.denominator > 0) {
            aeStepEv = step.numerator.toFloat() / step.denominator.toFloat()
        }

        val reader = ImageReader.newInstance(width, height, ImageFormat.YUV_420_888, 2)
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
                    applyDirectives(report)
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
                    addTarget(previewSurface)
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
                    listOf(previewSurface, reader.surface),
                    object : CameraCaptureSession.StateCallback() {
                        override fun onConfigured(session: CameraCaptureSession) {
                            captureSession = session
                            session.setRepeatingRequest(builder.build(), null, handler)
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
            lastSurface?.let { s ->
                handler.post { openCamera(macroCameraId!!, s, 1920, 1080) }
                return
            }
        } else if (report.preferMacroLens == -1 && wideCameraId != null && wideCameraId != currentCameraId) {
            lastSurface?.let { s ->
                handler.post { openCamera(wideCameraId!!, s, 1920, 1080) }
                return
            }
        }

        val builder = requestBuilder ?: return
        val session = captureSession ?: return
        var dirty = false

        // Targeted Hardware AE/AF ROI on tracked barcode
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
            builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
            session.capture(builder.build(), null, handler)
            builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
            dirty = true
        }

        if (dirty) {
            session.setRepeatingRequest(builder.build(), null, handler)
        }
    }

    private fun closeCameraOnly() {
        captureSession?.close()
        captureSession = null
        cameraDevice?.close()
        cameraDevice = null
        imageReader?.close()
        imageReader = null
    }

    fun stop() {
        closeCameraOnly()
        thread.quitSafely()
    }
}
