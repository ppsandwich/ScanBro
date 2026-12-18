package dev.scanbro.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.SurfaceTexture
import android.net.Uri
import android.os.Bundle
import android.os.VibrationEffect
import android.os.Vibrator
import android.view.Surface
import android.view.TextureView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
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
    private val pausedState = mutableStateOf(false)
    private val xrayEnabledState = mutableStateOf(false)
    private val tapToPickState = mutableStateOf(false)
    private val crosshairState = mutableStateOf(false)
    private val dedupPolicyState = mutableIntStateOf(ScanBroNativeSession.DEDUP_HOLD_LOCK)
    private val snapshotState = mutableStateOf(FrameSnapshot())
    private val latestDecodedState = mutableStateOf<DecodedItem?>(null)
    private val historyState = mutableStateOf<List<HistoryRecord>>(emptyList())
    private val hasCameraPermission = mutableStateOf(false)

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
        super.onCreate(savedInstanceState)

        nativeSession = ScanBroNativeSession()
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
                    paused = pausedState.value,
                    xrayEnabled = xrayEnabledState.value,
                    tapToPickMode = tapToPickState.value,
                    crosshairMode = crosshairState.value,
                    dedupPolicy = dedupPolicyState.intValue,
                    snapshot = snapshotState.value,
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
                    onTogglePause = {
                        val next = !pausedState.value
                        pausedState.value = next
                        cameraController?.isPaused = next
                        nativeSession.setPaused(next)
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
                    onToggleCrosshair = {
                        val next = !crosshairState.value
                        crosshairState.value = next
                        nativeSession.setCrosshairMode(next)
                    },
                    onSelectDedupPolicy = { pol ->
                        dedupPolicyState.intValue = pol
                        nativeSession.setDedupPolicy(pol, 1500L)
                    },
                    onPickBarcode = { item ->
                        val now = System.currentTimeMillis()
                        if (nativeSession.appendManual(item.payload, item.symbology, now)) {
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
                                    surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                                        override fun onSurfaceTextureAvailable(st: SurfaceTexture, w: Int, h: Int) {
                                            st.setDefaultBufferSize(1920, 1080)
                                            val ctrl = Camera2Controller(ctx, nativeSession) { snap, newScans, bufText ->
                                                runOnUiThread {
                                                    snapshotState.value = snap
                                                    if (newScans > 0) {
                                                        triggerHaptic(45)
                                                        scanTextState.value = bufText
                                                        scanCountState.intValue = snap.count
                                                        canUndoState.value = snap.canUndo
                                                        canRedoState.value = snap.canRedo
                                                        pausedState.value = snap.paused
                                                        cameraController?.isPaused = snap.paused
                                                        historyDb.saveActiveBuffer(nativeSession.copyText())
                                                        snap.results.firstOrNull()?.let { item ->
                                                            latestDecodedState.value = item
                                                            historyDb.recordScan(item, System.currentTimeMillis())
                                                            historyState.value = historyDb.searchHistory("")
                                                        }
                                                    }
                                                }
                                            }
                                            cameraController = ctrl
                                            ctrl.start(Surface(st))
                                        }

                                        override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, w: Int, h: Int) {}
                                        override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                                            cameraController?.stop()
                                            cameraController = null
                                            return true
                                        }
                                        override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
                                    }
                                }
                            },
                            modifier = Modifier.fillMaxSize()
                        )
                    }
                )
            }
            }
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

    override fun onDestroy() {
        cameraController?.stop()
        nativeSession.close()
        historyDb.close()
        super.onDestroy()
    }
}
