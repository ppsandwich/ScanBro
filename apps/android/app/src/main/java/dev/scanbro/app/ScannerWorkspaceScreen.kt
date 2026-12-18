package dev.scanbro.app

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.res.Configuration
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlin.math.PI

private val AccentLime = Color(0xFFC7F540)
private val AccentAmber = Color(0xFFFFB74D)
private val LaserRed = Color(0xFFFF2D2D)
private val SurfaceDark = Color(0xFF0E0E10)
private val ToolbarDark = Color(0xFF1A1A1E)
private val EditorDark = Color(0xFF111114)

// Normalized viewfinder bounds for the centered barcode alignment box & red laser guide
internal const val SCAN_BOX_LEFT = 0.07f
internal const val SCAN_BOX_RIGHT = 0.93f
internal const val SCAN_BOX_TOP = 0.33f
internal const val SCAN_BOX_BOTTOM = 0.67f

/** Maps a pixel coordinate inside the viewfinder back to raw normalized sensor `(u, v)`. */
fun mapViewPointToSensor(
    viewX: Float,
    viewY: Float,
    viewW: Float,
    viewH: Float,
    geom: CameraGeometry
): Pair<Float, Float> {
    val relRot = geom.relativeRotationDegrees
    val rotated = relRot % 180 != 0
    val dispW = (if (rotated) geom.bufferHeight else geom.bufferWidth).toFloat().coerceAtLeast(1f)
    val dispH = (if (rotated) geom.bufferWidth else geom.bufferHeight).toFloat().coerceAtLeast(1f)
    val scale = maxOf(viewW / dispW, viewH / dispH)
    val drawnW = dispW * scale
    val drawnH = dispH * scale
    val offsetX = (viewW - drawnW) * 0.5f
    val offsetY = (viewH - drawnH) * 0.5f

    val nx = ((viewX - offsetX) / drawnW).coerceIn(0f, 1f)
    val ny = ((viewY - offsetY) / drawnH).coerceIn(0f, 1f)
    val (u, v) = when (relRot) {
        90 -> ny to (1f - nx)
        180 -> (1f - nx) to (1f - ny)
        270 -> (1f - ny) to nx
        else -> nx to ny
    }
    return u.coerceIn(0f, 1f) to v.coerceIn(0f, 1f)
}

/** Computes the exact raw-sensor bounding box & laser-line angle matching the visible scan frame. */
fun computeSensorScanRegion(
    viewW: Float,
    viewH: Float,
    geom: CameraGeometry
): SensorScanRegion {
    val corners = listOf(
        mapViewPointToSensor(SCAN_BOX_LEFT * viewW, SCAN_BOX_TOP * viewH, viewW, viewH, geom),
        mapViewPointToSensor(SCAN_BOX_RIGHT * viewW, SCAN_BOX_TOP * viewH, viewW, viewH, geom),
        mapViewPointToSensor(SCAN_BOX_RIGHT * viewW, SCAN_BOX_BOTTOM * viewH, viewW, viewH, geom),
        mapViewPointToSensor(SCAN_BOX_LEFT * viewW, SCAN_BOX_BOTTOM * viewH, viewW, viewH, geom)
    )
    val uMin = corners.minOf { it.first }.coerceIn(0f, 0.94f)
    val uMax = corners.maxOf { it.first }.coerceIn(uMin + 0.06f, 1f)
    val vMin = corners.minOf { it.second }.coerceIn(0f, 0.94f)
    val vMax = corners.maxOf { it.second }.coerceIn(vMin + 0.06f, 1f)
    val laserAngleRad = if (geom.relativeRotationDegrees % 180 != 0) (PI / 2.0).toFloat() else 0f
    return SensorScanRegion(
        x = uMin,
        y = vMin,
        width = uMax - uMin,
        height = vMax - vMin,
        laserAngleRad = laserAngleRad
    )
}

/**
 * Complete ScanBro Android Workspace (PRD Section 7 & 8):
 * - Adaptive Portrait (split top/bottom) & Landscape (side-by-side) layout
 * - Live oriented AR polygon overlay + Multi-Barcode Shelf Tap-to-Pick + Crosshair toggle
 * - Live X-Ray Scan Lab oscilloscope & ISO/IEC 15416 quality grade HUD
 * - Large scrollable monospace textarea (one scan per line) with Undo, Redo, Copy, Pause, Clear
 * - Offline History / GS1 Inspector / Settings / TXT+CSV+JSON Export sheet
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ScannerWorkspaceScreen(
    scanText: String,
    scanCount: Int,
    canUndo: Boolean,
    canRedo: Boolean,
    isScanning: Boolean,
    xrayEnabled: Boolean,
    tapToPickMode: Boolean,
    dedupPolicy: Int,
    snapshot: FrameSnapshot,
    cameraGeometry: CameraGeometry,
    latestDecoded: DecodedItem?,
    historyRecords: List<HistoryRecord>,
    onManualEdit: (String) -> Unit,
    onUndo: () -> Unit,
    onRedo: () -> Unit,
    onToggleScan: () -> Unit,
    onClear: () -> Unit,
    onCopyText: () -> String,
    onToggleXRay: () -> Unit,
    onTogglePickMode: () -> Unit,
    onTapViewfinder: (Float, Float, Float, Float) -> Unit,
    onSelectDedupPolicy: (Int) -> Unit,
    onPickBarcode: (DecodedItem) -> Unit,
    onGalleryRescue: () -> Unit,
    onShareExport: (String, String) -> Unit,
    onSearchHistory: (String) -> Unit,
    viewfinderContent: @Composable BoxScope.() -> Unit
) {
    val context = LocalContext.current
    val isLandscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
    var copiedBanner by remember { mutableStateOf<String?>(null) }
    var showDrawerSheet by remember { mutableStateOf(false) }
    var focusTapOffset by remember { mutableStateOf<Offset?>(null) }

    LaunchedEffect(focusTapOffset) {
        if (focusTapOffset != null) {
            delay(850L)
            focusTapOffset = null
        }
    }

    val viewfinderBlock: @Composable (Modifier) -> Unit = { mod ->
        Box(
            modifier = mod
                .background(Color.Black)
                .clipToBounds()
                .pointerInput(Unit) {
                    detectTapGestures { tap ->
                        focusTapOffset = tap
                        onTapViewfinder(tap.x, tap.y, size.width.toFloat(), size.height.toFloat())
                    }
                }
        ) {
            viewfinderContent()

            // Bounded scan box + red laser line + live locked AR polygon + tap-to-focus ring
            ScanBoxAndArCanvas(
                snapshot = snapshot,
                cameraGeometry = cameraGeometry,
                isScanning = isScanning,
                focusTapOffset = focusTapOffset,
                modifier = Modifier.fillMaxSize().clipToBounds()
            )

            // Alignment guide caption just under the scan box
            Text(
                text = if (isScanning) "Scanning inside frame…" else "Line up barcode with red line · Tap to focus",
                color = if (isScanning) AccentLime else Color.White.copy(alpha = 0.78f),
                fontFamily = FontFamily.Monospace,
                fontSize = 11.sp,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = if (xrayEnabled) 96.dp else 14.dp)
                    .background(Color(0x88000000), RoundedCornerShape(10.dp))
                    .padding(horizontal = 10.dp, vertical = 4.dp)
            )

            // Top utility chip strip (inset cleanly below Android status bar & cutout)
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier
                    .align(Alignment.TopStart)
                    .statusBarsPadding()
                    .displayCutoutPadding()
                    .padding(10.dp)
            ) {
                ModeChip("X-Ray", xrayEnabled, onToggleXRay)
                ModeChip("Pick", tapToPickMode, onTogglePickMode)
                ModeChip("Photo", false, onGalleryRescue)
                ModeChip("Lab", false) { showDrawerSheet = true }
            }

            // Copy confirmation badge
            copiedBanner?.let { msg ->
                Surface(
                    color = AccentLime,
                    shape = RoundedCornerShape(20.dp),
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .statusBarsPadding()
                        .padding(10.dp)
                ) {
                    Text(
                        text = msg,
                        color = Color.Black,
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                        fontSize = 12.sp,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp)
                    )
                }
            }

            // Smart non-nagging coaching cue (only after >1.2s undecoded localization)
            snapshot.coachingCue?.let { cue ->
                Surface(
                    color = Color(0xCC1A1A1E),
                    shape = RoundedCornerShape(16.dp),
                    modifier = Modifier
                        .align(Alignment.Center)
                        .padding(horizontal = 24.dp)
                ) {
                    Text(
                        text = cue,
                        color = AccentAmber,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 13.sp,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp)
                    )
                }
            }

            // Multi-Barcode Tap-to-Pick floating pills
            if (tapToPickMode && snapshot.results.isNotEmpty()) {
                Column(
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .padding(bottom = if (xrayEnabled) 96.dp else 12.dp)
                ) {
                    snapshot.results.take(4).forEach { item ->
                        Surface(
                            color = Color(0xEE18181C),
                            shape = RoundedCornerShape(12.dp),
                            modifier = Modifier.clickable { onPickBarcode(item) }
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp)
                            ) {
                                Text(
                                    text = "+ ${item.payload}",
                                    color = AccentLime,
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = FontWeight.Bold,
                                    fontSize = 13.sp
                                )
                                Text(
                                    text = item.symbology,
                                    color = Color(0xFFAAAAAA),
                                    fontSize = 11.sp
                                )
                            }
                        }
                    }
                }
            }

            // Live X-Ray Scan Lab oscilloscope + telemetry HUD
            if (xrayEnabled) {
                snapshot.xray?.let { xr ->
                    XRayOscilloscopeHud(
                        xray = xr,
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .fillMaxWidth()
                            .padding(8.dp)
                    )
                }
            }
        }
    }

    val bufferBlock: @Composable (Modifier) -> Unit = { mod ->
        Column(
            modifier = mod
                .background(EditorDark)
                .navigationBarsPadding()
                .imePadding()
        ) {
            // Large primary trigger button in the thumb zone: press to scan until one barcode is identified
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(ToolbarDark)
                    .padding(horizontal = 12.dp, vertical = 10.dp)
            ) {
                Button(
                    onClick = onToggleScan,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = if (isScanning) Color(0xFF2B2412) else AccentLime,
                        contentColor = if (isScanning) AccentAmber else Color.Black
                    ),
                    border = if (isScanning) BorderStroke(2.dp, AccentAmber) else null,
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(58.dp)
                        .semantics {
                            contentDescription = if (isScanning) "Stop scanning" else "Start scanning barcode"
                        }
                ) {
                    if (isScanning) {
                        CircularProgressIndicator(
                            color = AccentAmber,
                            strokeWidth = 2.5.dp,
                            modifier = Modifier.size(20.dp)
                        )
                        Spacer(modifier = Modifier.width(12.dp))
                        Text(
                            text = "SCANNING…  TAP TO STOP",
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.Bold,
                            fontSize = 15.sp
                        )
                    } else {
                        Text(
                            text = "SCAN BARCODE",
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.ExtraBold,
                            fontSize = 17.sp,
                            letterSpacing = 1.sp
                        )
                    }
                }
            }

            // Secondary one-handed toolbar: Undo, Redo, Count, Clear, Copy
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .background(ToolbarDark)
                    .padding(start = 8.dp, end = 12.dp, bottom = 8.dp)
            ) {
                TextButton(
                    onClick = onUndo,
                    enabled = canUndo,
                    modifier = Modifier
                        .defaultMinSize(minWidth = 48.dp, minHeight = 44.dp)
                        .semantics { contentDescription = "Undo last scan" }
                ) {
                    Text(
                        "Undo",
                        color = if (canUndo) Color.White else Color(0xFF555560),
                        fontFamily = FontFamily.Monospace
                    )
                }
                TextButton(
                    onClick = onRedo,
                    enabled = canRedo,
                    modifier = Modifier
                        .defaultMinSize(minWidth = 48.dp, minHeight = 44.dp)
                        .semantics { contentDescription = "Redo scan" }
                ) {
                    Text(
                        "Redo",
                        color = if (canRedo) Color.White else Color(0xFF555560),
                        fontFamily = FontFamily.Monospace
                    )
                }
                Spacer(modifier = Modifier.weight(1f))
                Surface(color = Color(0xFF2B2B32), shape = CircleShape) {
                    Text(
                        text = "$scanCount",
                        color = Color.White,
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                        fontSize = 12.sp,
                        modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp)
                    )
                }
                TextButton(
                    onClick = onClear,
                    modifier = Modifier.defaultMinSize(minWidth = 48.dp, minHeight = 44.dp)
                ) {
                    Text("Clear", color = Color(0xFFFF8A80), fontSize = 12.sp)
                }
                OutlinedButton(
                    onClick = {
                        val payload = onCopyText()
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("ScanBro Scans", payload))
                        copiedBanner = "Copied $scanCount scan${if (scanCount == 1) "" else "s"}"
                    },
                    border = BorderStroke(1.5.dp, AccentLime),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = AccentLime),
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier
                        .defaultMinSize(minHeight = 44.dp)
                        .semantics { contentDescription = "Copy all scans to clipboard" }
                ) {
                    Text("Copy", fontFamily = FontFamily.Monospace, fontWeight = FontWeight.Bold)
                }
            }

            // Compact metadata pill for latest scan (tap to open GS1/History Inspector)
            latestDecoded?.let { item ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(Color(0xFF151519))
                        .clickable { showDrawerSheet = true }
                        .padding(horizontal = 12.dp, vertical = 5.dp)
                ) {
                    Text(
                        text = "${item.symbology} · ${item.tier}",
                        color = AccentLime,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 11.sp
                    )
                    if (item.grade.isNotEmpty()) {
                        Text(
                            text = "Grade ${item.grade}",
                            color = Color(0xFFBBBBCC),
                            fontFamily = FontFamily.Monospace,
                            fontSize = 11.sp
                        )
                    }
                    if (item.gs1.isNotEmpty()) {
                        Text(
                            text = "GS1 (${item.gs1.size} AIs)",
                            color = AccentAmber,
                            fontFamily = FontFamily.Monospace,
                            fontSize = 11.sp
                        )
                    }
                }
            }

            // Large scrollable monospace textarea (one scan per line)
            OutlinedTextField(
                value = scanText,
                onValueChange = onManualEdit,
                placeholder = {
                    Text(
                        "Tap SCAN BARCODE to scan — one scan per line",
                        color = Color(0xFF666670),
                        fontFamily = FontFamily.Monospace,
                        fontSize = 14.sp
                    )
                },
                textStyle = TextStyle(
                    color = Color.White,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 16.sp,
                    lineHeight = 24.sp
                ),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedContainerColor = EditorDark,
                    unfocusedContainerColor = EditorDark,
                    focusedBorderColor = Color.Transparent,
                    unfocusedBorderColor = Color.Transparent
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .padding(horizontal = 6.dp)
            )
        }
    }

    if (isLandscape) {
        Row(modifier = Modifier.fillMaxSize().background(SurfaceDark)) {
            viewfinderBlock(Modifier.fillMaxHeight().weight(0.48f))
            bufferBlock(Modifier.fillMaxHeight().weight(0.52f))
        }
    } else {
        Column(modifier = Modifier.fillMaxSize().background(SurfaceDark)) {
            viewfinderBlock(Modifier.fillMaxWidth().weight(0.46f))
            bufferBlock(Modifier.fillMaxWidth().weight(0.54f))
        }
    }

    if (showDrawerSheet) {
        ModalBottomSheet(
            onDismissRequest = { showDrawerSheet = false },
            containerColor = ToolbarDark,
            contentColor = Color.White
        ) {
            InspectorAndHistorySheet(
                latestDecoded = latestDecoded,
                dedupPolicy = dedupPolicy,
                historyRecords = historyRecords,
                onSelectDedupPolicy = onSelectDedupPolicy,
                onShareExport = onShareExport,
                onSearchHistory = onSearchHistory
            )
        }
    }
}

@Composable
private fun ModeChip(label: String, active: Boolean, onClick: () -> Unit) {
    Surface(
        color = if (active) AccentLime else Color(0xBB18181C),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.clickable(onClick = onClick)
    ) {
        Text(
            text = label,
            color = if (active) Color.Black else Color.White,
            fontFamily = FontFamily.Monospace,
            fontWeight = FontWeight.SemiBold,
            fontSize = 11.sp,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
        )
    }
}

@Composable
private fun ScanBoxAndArCanvas(
    snapshot: FrameSnapshot,
    cameraGeometry: CameraGeometry,
    isScanning: Boolean,
    focusTapOffset: Offset?,
    modifier: Modifier
) {
    Canvas(modifier = modifier) {
        val w = size.width
        val h = size.height
        if (w <= 0f || h <= 0f) return@Canvas

        // 1. Bounded scan window + dimmed outer scrim
        val boxL = SCAN_BOX_LEFT * w
        val boxR = SCAN_BOX_RIGHT * w
        val boxT = SCAN_BOX_TOP * h
        val boxB = SCAN_BOX_BOTTOM * h
        val boxW = boxR - boxL
        val boxH = boxB - boxT
        val scrim = Color(0x8A000000)

        drawRect(scrim, topLeft = Offset(0f, 0f), size = Size(w, boxT))
        drawRect(scrim, topLeft = Offset(0f, boxB), size = Size(w, h - boxB))
        drawRect(scrim, topLeft = Offset(0f, boxT), size = Size(boxL, boxH))
        drawRect(scrim, topLeft = Offset(boxR, boxT), size = Size(w - boxR, boxH))

        // Subtle frame outline + crisp corner brackets
        val hasLock = snapshot.results.isNotEmpty()
        val frameColor = when {
            hasLock -> AccentLime
            isScanning -> AccentLime
            else -> Color.White.copy(alpha = 0.88f)
        }
        drawRect(
            color = frameColor.copy(alpha = 0.25f),
            topLeft = Offset(boxL, boxT),
            size = Size(boxW, boxH),
            style = Stroke(width = 2f)
        )

        val cornerLen = (minOf(boxW, boxH) * 0.16f).coerceIn(24f, 52f)
        val bracketStroke = Stroke(width = 6f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        val cornersPath = Path().apply {
            // Top-left
            moveTo(boxL, boxT + cornerLen)
            lineTo(boxL, boxT)
            lineTo(boxL + cornerLen, boxT)
            // Top-right
            moveTo(boxR - cornerLen, boxT)
            lineTo(boxR, boxT)
            lineTo(boxR, boxT + cornerLen)
            // Bottom-right
            moveTo(boxR, boxB - cornerLen)
            lineTo(boxR, boxB)
            lineTo(boxR - cornerLen, boxB)
            // Bottom-left
            moveTo(boxL + cornerLen, boxB)
            lineTo(boxL, boxB)
            lineTo(boxL, boxB - cornerLen)
        }
        drawPath(cornersPath, color = frameColor, style = bracketStroke)

        // 2. Horizontal glowing red laser alignment line straight across center of scan box
        val midY = (boxT + boxB) * 0.5f
        val lineInset = 18f
        drawLine(
            color = LaserRed.copy(alpha = if (isScanning) 0.45f else 0.28f),
            start = Offset(boxL + lineInset, midY),
            end = Offset(boxR - lineInset, midY),
            strokeWidth = if (isScanning) 11f else 8f,
            cap = StrokeCap.Round
        )
        drawLine(
            color = LaserRed,
            start = Offset(boxL + lineInset, midY),
            end = Offset(boxR - lineInset, midY),
            strokeWidth = if (isScanning) 3.5f else 2.5f,
            cap = StrokeCap.Round
        )

        // 3. Verified locked barcode polygon (mapped 1:1 from raw sensor to TextureView center-crop)
        if (snapshot.results.isNotEmpty()) {
            val relRot = cameraGeometry.relativeRotationDegrees
            val rotated = relRot % 180 != 0
            val dispW = (if (rotated) cameraGeometry.bufferHeight else cameraGeometry.bufferWidth)
                .toFloat().coerceAtLeast(1f)
            val dispH = (if (rotated) cameraGeometry.bufferWidth else cameraGeometry.bufferHeight)
                .toFloat().coerceAtLeast(1f)
            val scale = maxOf(w / dispW, h / dispH)
            val drawnW = dispW * scale
            val drawnH = dispH * scale
            val offsetX = (w - drawnW) * 0.5f
            val offsetY = (h - drawnH) * 0.5f

            fun mapSensorPoint(pt: NormPoint): Offset {
                val (nx, ny) = when (relRot) {
                    90 -> (1f - pt.y) to pt.x
                    180 -> (1f - pt.x) to (1f - pt.y)
                    270 -> pt.y to (1f - pt.x)
                    else -> pt.x to pt.y
                }
                return Offset(offsetX + nx * drawnW, offsetY + ny * drawnH)
            }

            snapshot.results.forEach { res ->
                if (res.polygon.size == 4) {
                    val p0 = mapSensorPoint(res.polygon[0])
                    val path = Path().apply {
                        moveTo(p0.x, p0.y)
                        for (i in 1 until 4) {
                            val pi = mapSensorPoint(res.polygon[i])
                            lineTo(pi.x, pi.y)
                        }
                        close()
                    }
                    drawPath(path, color = AccentLime.copy(alpha = 0.16f))
                    drawPath(
                        path,
                        color = AccentLime,
                        style = Stroke(width = 5f, join = StrokeJoin.Round)
                    )
                }
            }
        }

        // 4. Tap-to-focus indicator ring
        focusTapOffset?.let { tap ->
            drawCircle(
                color = AccentLime.copy(alpha = 0.9f),
                radius = 40f,
                center = tap,
                style = Stroke(width = 3f)
            )
            drawCircle(
                color = AccentLime.copy(alpha = 0.2f),
                radius = 40f,
                center = tap
            )
        }
    }
}

@Composable
private fun XRayOscilloscopeHud(xray: XRaySnapshot, modifier: Modifier) {
    Column(
        modifier = modifier
            .background(Color(0xCC0D0D10), RoundedCornerShape(10.dp))
            .padding(8.dp)
    ) {
        Row(
            horizontalArrangement = Arrangement.SpaceBetween,
            modifier = Modifier.fillMaxWidth()
        ) {
            Text(
                text = "X-RAY · ${xray.tier.ifEmpty { "SCAN" }} · Grade ${xray.grade.ifEmpty { "-" }}",
                color = AccentLime,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Bold,
                fontSize = 11.sp
            )
            Text(
                text = "X=${"%.1f".format(xray.xDimPx)}px  σ=${"%.1f".format(xray.blurSigmaPx)}  Glare=${(xray.glareRatio * 100).toInt()}%  ${xray.latencyUs / 1000}ms",
                color = Color(0xFFCCCCD8),
                fontFamily = FontFamily.Monospace,
                fontSize = 10.sp
            )
        }
        Spacer(modifier = Modifier.height(4.dp))
        Canvas(modifier = Modifier.fillMaxWidth().height(46.dp)) {
            val wf = xray.waveform
            if (wf.size >= 2) {
                val path = Path()
                val step = size.width / (wf.size - 1).toFloat()
                wf.forEachIndexed { idx, v ->
                    val x = idx * step
                    val y = size.height * (1f - v.coerceIn(0f, 1f))
                    if (idx == 0) path.moveTo(x, y) else path.lineTo(x, y)
                }
                drawPath(path, color = AccentLime, style = Stroke(width = 2.5f))
            }
        }
    }
}

@Composable
private fun InspectorAndHistorySheet(
    latestDecoded: DecodedItem?,
    dedupPolicy: Int,
    historyRecords: List<HistoryRecord>,
    onSelectDedupPolicy: (Int) -> Unit,
    onShareExport: (String, String) -> Unit,
    onSearchHistory: (String) -> Unit
) {
    var search by remember { mutableStateOf("") }

    Column(
        verticalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp)
    ) {
        Text(
            "Inspector, Export & Offline History",
            fontFamily = FontFamily.Monospace,
            fontWeight = FontWeight.Bold,
            fontSize = 16.sp
        )

        // GS1 AI Inspector (when latest scan is GS1-128)
        latestDecoded?.takeIf { it.gs1.isNotEmpty() }?.let { item ->
            Surface(color = Color(0xFF23232A), shape = RoundedCornerShape(10.dp)) {
                Column(modifier = Modifier.fillMaxWidth().padding(10.dp)) {
                    Text("GS1 Application Identifiers", color = AccentAmber, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                    item.gs1.forEach { el ->
                        Text(
                            "(${el.ai}) ${el.label}: ${el.value}",
                            fontFamily = FontFamily.Monospace,
                            fontSize = 12.sp,
                            color = Color.White
                        )
                    }
                }
            }
        }

        // Export buttons (100% offline OS Share Sheet)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = { onShareExport("txt", "text/plain") }) { Text("Share TXT") }
            OutlinedButton(onClick = { onShareExport("csv", "text/csv") }) { Text("Share CSV") }
            OutlinedButton(onClick = { onShareExport("json", "application/json") }) { Text("Share JSON") }
        }

        // Deduplication policy selector
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ModeChip("Hold-Lock", dedupPolicy == ScanBroNativeSession.DEDUP_HOLD_LOCK) {
                onSelectDedupPolicy(ScanBroNativeSession.DEDUP_HOLD_LOCK)
            }
            ModeChip("Unique Only", dedupPolicy == ScanBroNativeSession.DEDUP_UNIQUE_ONLY) {
                onSelectDedupPolicy(ScanBroNativeSession.DEDUP_UNIQUE_ONLY)
            }
            ModeChip("Pause/Scan", dedupPolicy == ScanBroNativeSession.DEDUP_PAUSE_AFTER_SCAN) {
                onSelectDedupPolicy(ScanBroNativeSession.DEDUP_PAUSE_AFTER_SCAN)
            }
        }

        // Offline SQLite History search
        OutlinedTextField(
            value = search,
            onValueChange = {
                search = it
                onSearchHistory(it)
            },
            placeholder = { Text("Search offline scan history...", fontSize = 13.sp) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth()
        )

        LazyColumn(modifier = Modifier.heightIn(max = 220.dp)) {
            items(historyRecords) { rec ->
                Row(
                    horizontalArrangement = Arrangement.SpaceBetween,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp)
                ) {
                    Text(rec.payload, fontFamily = FontFamily.Monospace, fontSize = 13.sp, color = Color.White)
                    Text("${rec.symbology} · ${rec.tier}", fontSize = 11.sp, color = Color(0xFF9999AA))
                }
            }
        }
        Spacer(modifier = Modifier.height(16.dp))
    }
}
