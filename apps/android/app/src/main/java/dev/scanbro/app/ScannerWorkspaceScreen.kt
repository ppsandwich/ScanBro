package dev.scanbro.app

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.res.Configuration
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val AccentLime = Color(0xFFC7F540)
private val AccentAmber = Color(0xFFFFB74D)
private val SurfaceDark = Color(0xFF0E0E10)
private val ToolbarDark = Color(0xFF1A1A1E)
private val EditorDark = Color(0xFF111114)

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
    crosshairMode: Boolean,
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
    onToggleCrosshair: () -> Unit,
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

    val viewfinderBlock: @Composable (Modifier) -> Unit = { mod ->
        Box(modifier = mod.background(Color.Black).clipToBounds()) {
            viewfinderContent()

            // Live oriented AR polygon + optional crosshair overlay (1:1 matched to TextureView center-crop)
            ArPolygonCanvas(
                snapshot = snapshot,
                cameraGeometry = cameraGeometry,
                isScanning = isScanning,
                crosshairMode = crosshairMode,
                modifier = Modifier.fillMaxSize().clipToBounds()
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
                ModeChip("Aim", crosshairMode, onToggleCrosshair)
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
private fun ArPolygonCanvas(
    snapshot: FrameSnapshot,
    cameraGeometry: CameraGeometry,
    isScanning: Boolean,
    crosshairMode: Boolean,
    modifier: Modifier
) {
    Canvas(modifier = modifier) {
        val w = size.width
        val h = size.height
        if (w <= 0f || h <= 0f) return@Canvas

        // Match the exact sensor-rotation + center-crop transform applied to TextureView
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

        fun buildPolyPath(pts: List<NormPoint>): Path {
            val p0 = mapSensorPoint(pts[0])
            return Path().apply {
                moveTo(p0.x, p0.y)
                for (i in 1 until pts.size) {
                    val pi = mapSensorPoint(pts[i])
                    lineTo(pi.x, pi.y)
                }
                close()
            }
        }

        // Candidate localized OBBs (only shown while actively scanning)
        if (isScanning) {
            snapshot.obbs.take(3).forEach { obb ->
                if (obb.corners.size == 4) {
                    val path = buildPolyPath(obb.corners)
                    drawPath(
                        path,
                        color = AccentAmber.copy(alpha = 0.40f),
                        style = Stroke(width = 2.5f, join = StrokeJoin.Round)
                    )
                }
            }
        }

        // Verified locked barcode AR polygons (crisp electric lime with subtle fill)
        snapshot.results.forEach { res ->
            if (res.polygon.size == 4) {
                val path = buildPolyPath(res.polygon)
                drawPath(path, color = AccentLime.copy(alpha = 0.14f))
                drawPath(
                    path,
                    color = AccentLime,
                    style = Stroke(width = 5.5f, join = StrokeJoin.Round)
                )
            }
        }

        // Optional precision crosshair aiming reticle
        if (crosshairMode) {
            val cx = w * 0.5f
            val cy = h * 0.5f
            val r = 28f
            drawLine(AccentLime, Offset(cx - r, cy), Offset(cx + r, cy), strokeWidth = 3f)
            drawLine(AccentLime, Offset(cx, cy - r), Offset(cx, cy + r), strokeWidth = 3f)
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
