package kim.jujin.dglc.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.BitmapFactory
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import kim.jujin.dglc.PreviewContent
import kim.jujin.dglc.PreviewReference
import kim.jujin.dglc.core.t
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private data class PreviewRow(val text: String, val heading: Boolean, val code: Boolean)
private sealed interface Preview {
    data class Picture(val bitmap: ImageBitmap) : Preview
    data class Document(val rows: List<PreviewRow>) : Preview
}

private fun decodePreview(file: PreviewReference, bytes: ByteArray): Preview {
    if (file.image) {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        require(bounds.outWidth in 1..8192 && bounds.outHeight in 1..8192 &&
            bounds.outWidth * bounds.outHeight <= 16_000_000 &&
            bounds.outMimeType in setOf("image/png", "image/jpeg", "image/webp", "image/gif")) { t("preview.image_error") }
        val image = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: error(t("preview.image_error"))
        return Preview.Picture(image.asImageBitmap())
    }
    var code = false
    return Preview.Document(bytes.decodeToString().removePrefix("\uFEFF").lineSequence().map { line ->
        val fence = line.startsWith("\u0060\u0060\u0060") || line.startsWith("~~~")
        val heading = !code && line.startsWith('#') && line.trimStart('#').startsWith(' ')
        PreviewRow(line, heading, code || fence).also { if (fence) code = !code }
    }.toList())
}

/** Only mounted after an explicit action. Neither the path nor the bytes are saved to disk. */
@Composable internal fun FilePreviewDialog(file: PreviewReference, host: String, close: () -> Unit,
    load: suspend () -> PreviewContent) {
    var preview by remember(file) { mutableStateOf<Preview?>(null) }
    var error by remember(file) { mutableStateOf<String?>(null) }
    var path by remember(file) { mutableStateOf(file.path) }
    val context = LocalContext.current
    val markdown = path.substringAfterLast('.').lowercase() in setOf("md", "markdown", "mdx")
    var formatted by remember(file) { mutableStateOf(markdown) }
    LaunchedEffect(file) {
        try {
            val data = load()
            path = data.path
            preview = withContext(Dispatchers.Default) { decodePreview(file, data.bytes) }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { error = e.message ?: t("files.invalid_path") }
    }
    Dialog(onDismissRequest = close, properties = mobileInputDialogProperties()) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().fillMaxSize()) {
                Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(host, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (markdown && preview is Preview.Document)
                        TextButton({ formatted = !formatted }) { Text(if (formatted) t("preview.raw") else t("preview.rendered")) }
                    TextButton(close) { Text(t("common.close")) }
                }
                Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(path + (file.line?.let { ":$it" } ?: ""), Modifier.weight(1f).heightIn(max = 80.dp).verticalScroll(rememberScrollState()),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton({
                        context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("DaGaLi", path))
                    }) { Text(t("preview.copy")) }
                }
                HorizontalDivider()
                Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                    when (val content = preview) {
                        is Preview.Picture -> Picture(content.bitmap, path)
                        is Preview.Document -> Document(content.rows, file.line, formatted)
                        null -> error?.let { Text(it, Modifier.padding(20.dp), color = MaterialTheme.colorScheme.error) }
                            ?: Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                CircularProgressIndicator()
                                Text(t("preview.loading"), Modifier.padding(12.dp))
                            }
                    }
                }
            }
        }
    }
}

@Composable private fun Picture(image: ImageBitmap, path: String) {
    var scale by remember(image) { mutableFloatStateOf(1f) }
    var offset by remember(image) { mutableStateOf(Offset.Zero) }
    Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.weight(1f).fillMaxWidth().clipToBounds().pointerInput(image) {
            detectTransformGestures { center, pan, zoom, _ ->
                val next = (scale * zoom).coerceIn(1f, 16f)
                val pivot = center - Offset(size.width / 2f, size.height / 2f)
                val moved = pivot + (offset - pivot) * (next / scale) + pan
                val dx = size.width * (next - 1f) / 2f
                val dy = size.height * (next - 1f) / 2f
                offset = Offset(moved.x.coerceIn(-dx, dx), moved.y.coerceIn(-dy, dy))
                scale = next
            }
        }) {
            Image(image, path.substringAfterLast('/'), Modifier.fillMaxSize().graphicsLayer {
                scaleX = scale
                scaleY = scale
                translationX = offset.x
                translationY = offset.y
            })
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton({ scale = (scale / 1.5f).coerceAtLeast(1f); offset = Offset.Zero }) { Text("−") }
            Text("${image.width} × ${image.height}", style = MaterialTheme.typography.labelSmall)
            TextButton({ scale = (scale * 1.5f).coerceAtMost(16f) }) { Text("+") }
            TextButton({ scale = 1f; offset = Offset.Zero }) { Text(t("preview.fit")) }
        }
    }
}

@Composable private fun Document(rows: List<PreviewRow>, line: Int?, formatted: Boolean) {
    val colors = MaterialTheme.colorScheme
    val state = rememberLazyListState(((line ?: 1).coerceAtMost(rows.size) - 4).coerceAtLeast(0))
    SelectionContainer {
        LazyColumn(Modifier.fillMaxSize(), state = state, contentPadding = PaddingValues(vertical = 12.dp)) {
            items(rows.size) { index ->
                val row = rows[index]
                val title = formatted && row.heading
                val background = when {
                    line == index + 1 -> colors.secondaryContainer
                    formatted && row.code -> colors.surfaceVariant
                    else -> colors.surface
                }
                Row(Modifier.fillMaxWidth().background(background).padding(horizontal = 12.dp, vertical = if (title) 6.dp else 1.dp)) {
                    if (!formatted) Text((index + 1).toString(), Modifier.width(54.dp), color = colors.onSurfaceVariant,
                        style = MaterialTheme.typography.labelSmall)
                    Text(if (title) row.text.trimStart('#').trimStart() else row.text, Modifier.weight(1f),
                        style = if (title) MaterialTheme.typography.titleMedium else MaterialTheme.typography.bodySmall,
                        fontFamily = if (!formatted || row.code) FontFamily.Monospace else FontFamily.Default)
                }
            }
        }
    }
}
