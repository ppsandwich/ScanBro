package dev.scanbro.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.net.Uri
import android.os.Bundle
import android.os.VibrationEffect
import android.os.Vibrator
import android.view.Surface
import android.view.TextureView
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import java.nio.ByteBuffer

/**
 * Main ScanBro Android entry point.
 * Strictly offline: zero network permissions, local SQLite buffer persistence,
 * Camera2 machine-vision scanning, Photo/Gallery Rescue, and OS Share Sheet exports.
 */
class MainActivity : ComponentActivity() {
    private lateinit var nativeSession: ScanBroNativeSession
    private lateinit var historyDb: ScanHistoryDb
    private var cameraController: Camera2Controller? = null

    private val scanTextState = mutableStateOf("")
    private val scanCountState = mutableIntStateOf(0)
    private val canUndoState = mutableStateOf(false)
    private val canRedoState = mutableStateOf(false)
    private val isScanningState = mutableStateOf(false)
    private val xrayEnabledState = mutableStateOf(false)
    private val tapToPickState = mutableStateOf(false)
    private val dedupPolicyState = mutableIntStateOf(ScanBroNativeSession.DEDUP_PAUSE_AFTER_SCAN)
    private val snapshotState = mutableStateOf(FrameSnapshot())
    private val cameraGeometryState = mutableStateOf(CameraGeometry())
    private val latestDecodedState = mutableStateOf<DecodedItem?>(null)
    private val historyState = mutableStateOf<List<HistoryRecord>>(emptyList())
    private val hasCameraPermission = mutableStateOf(false)
    private var previewTextureView: TextureView? = null

    private val requestCameraPerm = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        hasCameraPermission.value = granted
    }

    private val pickPhotoLauncher = registerForActivityResult(
        ActivityResultContracts.PickVisualMedia()
    ) { uri: Uri? ->
        if (uri != null) {
            rescuePhotoUri(uri)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
        )
        super.onCreate(savedInstanceState)

        nativeSession = ScanBroNativeSession()
        nativeSession.setDedupPolicy(ScanBroNativeSession.DEDUP_PAUSE_AFTER_SCAN, 0L)
        nativeSession.setPaused(true)
        historyDb = ScanHistoryDb(this)

        // Restore durable textarea buffer from offline SQLite across restarts
        val restored = historyDb.loadActiveBuffer()
        if (restored.isNotEmpty()) {
            nativeSession.applyManualEdit(restored, System.currentTimeMillis())
            syncBufferUiFromNative()
        }
        historyState.value = historyDb.searchHistory("")

        hasCameraPermission.value = ContextCompat.checkSelfPermission(
            this, Manifest.permission.CAMERA
        ) == PackageManager.PERMISSION_GRANTED
        if (!hasCameraPermission.value) {
            requestCameraPerm.launch(Manifest.permission.CAMERA)
        }

        // Handle incoming image shared from OS Share Sheet (Photo Rescue Mode)
        if (intent?.action == Intent.ACTION_SEND && intent.type?.startsWith("image/") == true) {
            @Suppress("DEPRECATION")
            val sharedUri: Uri? = intent.getParcelableExtra(Intent.EXTRA_STREAM)
            sharedUri?.let { rescuePhotoUri(it) }
        }

        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
            val granted by hasCameraPermission
            if (!granted) {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    Button(onClick = { requestCameraPerm.launch(Manifest.permission.CAMERA) }) {
                        Text("Grant Camera Permission for ScanBro")
                    }
                }
            } else {
                ScannerWorkspaceScreen(
                    scanText = scanTextState.value,
                    scanCount = scanCountState.intValue,
                    canUndo = canUndoState.value,
                    canRedo = canRedoState.value,
                    isScanning = isScanningState.value,
                    xrayEnabled = xrayEnabledState.value,
                    tapToPickMode = tapToPickState.value,
                    dedupPolicy = dedupPolicyState.intValue,
                    snapshot = snapshotState.value,
                    cameraGeometry = cameraGeometryState.value,
                    latestDecoded = latestDecodedState.value,
                    historyRecords = historyState.value,
                    onManualEdit = { newText ->
                        scanTextState.value = newText
                        nativeSession.applyManualEdit(newText, System.currentTimeMillis())
                        persistAndRefreshUndoRedo()
                    },
                    onUndo = {
                        if (nativeSession.undo()) {
                            syncBufferUiFromNative()
                        }
                    },
                    onRedo = {
                        if (nativeSession.redo()) {
                            syncBufferUiFromNative()
                        }
                    },
                    onToggleScan = {
                        if (isScanningState.value) {
                            stopScanning(clearOverlay = true)
                        } else {
                            startScanning()
                        }
                    },
                    onClear = {
                        nativeSession.clear()
                        syncBufferUiFromNative()
                    },
                    onCopyText = {
                        triggerHaptic(35)
                        nativeSession.copyText()
                    },
                    onToggleXRay = {
                        val next = !xrayEnabledState.value
                        xrayEnabledState.value = next
                        nativeSession.setXRayEnabled(next)
                    },
                    onTogglePickMode = {
                        val next = !tapToPickState.value
                        tapToPickState.value = next
                        nativeSession.setPickMode(next)
                    },
                    onTapViewfinder = { viewX, viewY, viewW, viewH ->
                        val (u, v) = mapViewPointToSensor(
                            viewX, viewY, viewW, viewH, cameraGeometryState.value
                        )
                        cameraController?.focusAtSensorPoint(u, v)
                    },
                    onSelectDedupPolicy = { pol ->
                        dedupPolicyState.intValue = pol
                        nativeSession.setDedupPolicy(pol, 1500L)
                    },
                    onPickBarcode = { item ->
                        val now = System.currentTimeMillis()
                        if (nativeSession.appendManual(item.payload, item.symbology, now)) {
                            stopScanning(clearOverlay = false)
                            historyDb.recordScan(item, now)
                            latestDecodedState.value = item
                            triggerHaptic(45)
                            syncBufferUiFromNative()
                            historyState.value = historyDb.searchHistory("")
                        }
                    },
                    onGalleryRescue = {
                        pickPhotoLauncher.launch(
                            PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)
                        )
                    },
                    onShareExport = { ext, mime ->
                        val content = when (ext) {
                            "csv" -> nativeSession.exportCsv()
                            "json" -> nativeSession.exportJson()
                            else -> nativeSession.copyText()
                        }
                        val sendIntent = Intent(Intent.ACTION_SEND).apply {
                            type = mime
                            putExtra(Intent.EXTRA_TEXT, content)
                        }
                        startActivity(Intent.createChooser(sendIntent, "Export ScanBro Scans"))
                    },
                    onSearchHistory = { q ->
                        historyState.value = historyDb.searchHistory(q)
                    },
                    viewfinderContent = {
                        AndroidView(
                            factory = { ctx ->
                                TextureView(ctx).apply {
                                    previewTextureView = this
                                    surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                                        override fun onSurfaceTextureAvailable(st: SurfaceTexture, w: Int, h: Int) {
                                            ensureCameraRunning(this@apply)
                                        }

                                        override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, w: Int, h: Int) {
                                            val geom = cameraGeometryState.value
                                            configureTextureTransform(this@apply, geom)
                                            syncScanRegionToCamera(this@apply, geom)
                                        }

                                        override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                                            cameraController?.pauseCamera()
                                            previewTextureView = null
                                            return true
                                        }

                                        override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
                                    }
                                }
                            },
                            update = { tv ->
                                val geom = cameraGeometryState.value
                                configureTextureTransform(tv, geom)
                                syncScanRegionToCamera(tv, geom)
                            },
                            modifier = Modifier.fillMaxSize()
                        )
                    }
                )
            }
            }
        }
    }

    private fun startScanning() {
        previewTextureView?.let { tv ->
            syncScanRegionToCamera(tv, cameraGeometryState.value)
        }
        snapshotState.value = FrameSnapshot()
        nativeSession.setPaused(false)
        cameraController?.isPaused = false
        cameraController?.ensureFocusedOnScanBox()
        isScanningState.value = true
        triggerHaptic(18)
    }

    private fun stopScanning(clearOverlay: Boolean) {
        cameraController?.isPaused = true
        cameraController?.resetCameraAdjustments()
        nativeSession.setPaused(true)
        isScanningState.value = false
        if (clearOverlay) {
            snapshotState.value = FrameSnapshot()
        }
    }

    private fun rescuePhotoUri(uri: Uri) {
        try {
            val stream = contentResolver.openInputStream(uri) ?: return
            val bmp = stream.use { BitmapFactory.decodeStream(it) } ?: return
            val rgbBmp = bmp.copy(Bitmap.Config.ARGB_8888, false)
            val w = rgbBmp.width
            val h = rgbBmp.height
            val pixels = IntArray(w * h)
            rgbBmp.getPixels(pixels, 0, w, 0, 0, w, h)
            val directRgb = ByteBuffer.allocateDirect(w * h * 3)
            for (px in pixels) {
                directRgb.put(((px shr 16) and 0xFF).toByte())
                directRgb.put(((px shr 8) and 0xFF).toByte())
                directRgb.put((px and 0xFF).toByte())
            }
            directRgb.rewind()
            val now = System.currentTimeMillis()
            val items = nativeSession.decodeStillRgb(directRgb, w, h, w * 3, now, autoAppend = true)
            if (items.isNotEmpty()) {
                triggerHaptic(55)
                latestDecodedState.value = items.first()
                items.forEach { historyDb.recordScan(it, now) }
                syncBufferUiFromNative()
                historyState.value = historyDb.searchHistory("")
            }
        } catch (_: Exception) {
        }
    }

    private fun syncBufferUiFromNative() {
        val copy = nativeSession.copyText()
        scanTextState.value = if (copy.isEmpty()) "" else "$copy\n"
        scanCountState.intValue = if (copy.isEmpty()) 0 else copy.split('\n').size
        persistAndRefreshUndoRedo()
    }

    private fun persistAndRefreshUndoRedo() {
        canUndoState.value = nativeSession.canUndo()
        canRedoState.value = nativeSession.canRedo()
        historyDb.saveActiveBuffer(nativeSession.copyText())
    }

    private fun triggerHaptic(durationMs: Long) {
        @Suppress("DEPRECATION")
        val vib = getSystemService(VIBRATOR_SERVICE) as? Vibrator ?: return
        vib.vibrate(VibrationEffect.createOneShot(durationMs, VibrationEffect.DEFAULT_AMPLITUDE))
    }

    /**
     * Applies an exact aspect-preserving center-crop + display-rotation matrix to the Camera2
     * TextureView so the live preview has 0% stretch/distortion and aligns 1:1 with ArPolygonCanvas.
     */
    private fun configureTextureTransform(tv: TextureView, geom: CameraGeometry) {
        val viewW = tv.width.toFloat()
        val viewH = tv.height.toFloat()
        if (viewW <= 0f || viewH <= 0f || geom.bufferWidth <= 0 || geom.bufferHeight <= 0) return

        val matrix = Matrix()
        val viewRect = RectF(0f, 0f, viewW, viewH)
        val cx = viewRect.centerX()
        val cy = viewRect.centerY()

        // Camera2 writes the buffer into SurfaceTexture already upright in natural portrait (ROTATION_0)
        val sensorRotated = geom.sensorOrientation % 180 != 0
        val natW = (if (sensorRotated) geom.bufferHeight else geom.bufferWidth).toFloat()
        val natH = (if (sensorRotated) geom.bufferWidth else geom.bufferHeight).toFloat()

        val bufferRect = RectF(0f, 0f, natW, natH)
        bufferRect.offset(cx - bufferRect.centerX(), cy - bufferRect.centerY())
        matrix.setRectToRect(viewRect, bufferRect, Matrix.ScaleToFit.FILL)

        val rot = geom.displayRotation
        val isLandscapeRot = rot == Surface.ROTATION_90 || rot == Surface.ROTATION_270
        val dispW = if (isLandscapeRot) natH else natW
        val dispH = if (isLandscapeRot) natW else natH

        val scale = maxOf(viewW / dispW, viewH / dispH)
        matrix.postScale(scale, scale, cx, cy)
        when (rot) {
            Surface.ROTATION_90 -> matrix.postRotate(-90f, cx, cy)
            Surface.ROTATION_270 -> matrix.postRotate(90f, cx, cy)
            Surface.ROTATION_180 -> matrix.postRotate(180f, cx, cy)
        }
        tv.setTransform(matrix)
    }

    private fun syncScanRegionToCamera(tv: TextureView, geom: CameraGeometry) {
        val viewW = tv.width.toFloat()
        val viewH = tv.height.toFloat()
        if (viewW <= 0f || viewH <= 0f || geom.bufferWidth <= 0 || geom.bufferHeight <= 0) return
        val region = computeSensorScanRegion(viewW, viewH, geom)
        cameraController?.updateScanRegion(region)
            ?: nativeSession.setScanRegion(
                region.x,
                region.y,
                region.width,
                region.height,
                region.laserAngleRad
            )
    }

    override fun onResume() {
        super.onResume()
        hasCameraPermission.value = ContextCompat.checkSelfPermission(
            this, Manifest.permission.CAMERA
        ) == PackageManager.PERMISSION_GRANTED
        if (hasCameraPermission.value) {
            previewTextureView?.let { tv ->
                if (tv.isAvailable) {
                    ensureCameraRunning(tv)
                }
            }
        }
    }

    override fun onPause() {
        stopScanning(clearOverlay = false)
        cameraController?.pauseCamera()
        super.onPause()
    }

    private fun ensureCameraRunning(tv: TextureView) {
        val st = tv.surfaceTexture ?: return
        val ctrl = cameraController ?: Camera2Controller(
            context = this,
            nativeSession = nativeSession,
            onGeometryChanged = { geom ->
                runOnUiThread {
                    cameraGeometryState.value = geom
                    previewTextureView?.let { activeTv ->
                        configureTextureTransform(activeTv, geom)
                        syncScanRegionToCamera(activeTv, geom)
                    }
                }
            },
            onFrameUpdate = { snap, newScans, bufText ->
                runOnUiThread {
                    if (newScans > 0) {
                        isScanningState.value = false
                        cameraController?.isPaused = true
                        snapshotState.value = snap
                        triggerHaptic(45)
                        scanTextState.value = bufText
                        scanCountState.intValue = snap.count
                        canUndoState.value = snap.canUndo
                        canRedoState.value = snap.canRedo
                        historyDb.saveActiveBuffer(nativeSession.copyText())
                        snap.results.firstOrNull()?.let { item ->
                            latestDecodedState.value = item
                            historyDb.recordScan(item, System.currentTimeMillis())
                            historyState.value = historyDb.searchHistory("")
                        }
                    } else if (isScanningState.value) {
                        snapshotState.value = snap
                    }
                }
            }
        ).also { cameraController = it }
        ctrl.isPaused = !isScanningState.value
        ctrl.start(st)
    }

    override fun onDestroy() {
        cameraController?.stop()
        nativeSession.close()
        historyDb.close()
        super.onDestroy()
    }
}
