package kim.jujin.dglc.ui

import android.graphics.Paint
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.key.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import kim.jujin.dglc.TextFileEditor
import kim.jujin.dglc.core.t

private val tokens = Regex("""#[^\n]*|//[^\n]*|"[^"\n]*"|'[^'\n]*'|\b(?:true|false|null|if|then|else|fi|for|in|do|done|export|return|function|def|class|import|const|let|var|\d+)\b""")

@Composable
internal fun SftpEditor(editor: TextFileEditor, save: () -> Unit, close: () -> Unit) {
    var confirm by remember(editor) { mutableStateOf(false) }
    val dismiss = {
        if (!editor.saving) {
            if (editor.dirty) confirm = true else close()
        }
    }
    val colors = MaterialTheme.colorScheme
    val canSave = editor.dirty && !editor.saving
    Dialog(onDismissRequest = dismiss, properties = mobileInputDialogProperties()) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 8.dp)
                .onPreviewKeyEvent { event ->
                    if (event.type != KeyEventType.KeyDown || !event.isCtrlPressed) false else when (event.key) {
                        Key.S -> { if (canSave) save(); true }
                        Key.F -> { editor.searching = true; true }
                        Key.Z -> { editor.history(event.isShiftPressed); true }
                        Key.Y -> { editor.history(true); true }
                        else -> false
                    }
                }) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    TextButton(dismiss, enabled = !editor.saving) { Text(t("common.close")) }
                    Text((if (editor.dirty) "● " else "") + editor.path, Modifier.weight(1f),
                        style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.StartEllipsis)
                    Button(save, enabled = canSave) { Text(t(if (editor.saving) "editor.saving" else "common.save")) }
                }
                if (!editor.searching) Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically) {
                    TextButton({ editor.history(false) }, enabled = !editor.saving && editor.canUndo) { Text(t("editor.undo")) }
                    TextButton({ editor.history(true) }, enabled = !editor.saving && editor.canRedo) { Text(t("editor.redo")) }
                    TextButton({ editor.searching = true }) { Text(t("editor.find")) }
                    TextButton({ editor.wrap = !editor.wrap }) { Text((if (editor.wrap) "✓ " else "") + t("editor.wrap")) }
                }
                if (editor.searching) {
                    Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        TextButton({ editor.searching = false }) { Text(t("common.close")) }
                        OutlinedTextField(editor.query, { editor.query = it }, Modifier.width(128.dp), singleLine = true,
                            placeholder = { Text(t("editor.find")) })
                        TextButton(editor::find) { Text(t("editor.next")) }
                        OutlinedTextField(editor.replacement, { editor.replacement = it }, Modifier.width(128.dp), singleLine = true,
                            placeholder = { Text(t("editor.replace")) })
                        TextButton({ editor.replace(false) }, enabled = !editor.saving) { Text(t("editor.replace")) }
                        TextButton({ editor.replace(true) }, enabled = !editor.saving) { Text(t("editor.replace_all")) }
                    }
                }
                editor.error?.let { Text(it, color = colors.error, style = MaterialTheme.typography.bodySmall, maxLines = 3) }
                CodeField(editor, Modifier.weight(1f).fillMaxWidth())
            }
        }
    }
    if (confirm) AlertDialog(onDismissRequest = { confirm = false }, title = { Text(t("editor.unsaved")) },
        text = { Text(t("editor.discard_note")) },
        confirmButton = { TextButton(close) { Text(t("editor.discard"), color = colors.error) } },
        dismissButton = { TextButton({ confirm = false }) { Text(t("common.cancel")) } })
}

@Composable internal actual fun rememberVibeExit(): () -> Unit {
    val activity = androidx.activity.compose.LocalActivity.current
    return { activity?.finish() }
}

@Composable
internal actual fun VibeBack(enabled: Boolean, back: () -> Unit) = androidx.activity.compose.BackHandler(enabled, back)

@Composable internal actual fun VibeFilePreview(file: kim.jujin.dglc.PreviewReference, host: String, close: () -> Unit,
    load: suspend () -> kim.jujin.dglc.PreviewContent) = FilePreviewDialog(file, host, close, load)

@Composable internal actual fun VibeCodeField(buffer: VibeBuffer, modifier: Modifier, readOnly: Boolean) =
    CodeField(buffer.editor, modifier, readOnly, buffer)

@Composable private fun CodeField(editor: TextFileEditor, modifier: Modifier, readOnly: Boolean = false, buffer: VibeBuffer? = null) {
    val colors = MaterialTheme.colorScheme
    val vertical = buffer?.vertical ?: rememberScrollState()
    val horizontal = buffer?.horizontal ?: rememberScrollState()
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val syntax = remember(colors) {
        VisualTransformation { text ->
            val result = buildAnnotatedString {
                append(text)
                tokens.findAll(text.text).forEach { token ->
                    val color = when (token.value.first()) {
                        '#', '/' -> colors.onSurfaceVariant
                        '"', '\'' -> colors.tertiary
                        else -> colors.primary
                    }
                    addStyle(SpanStyle(color = color), token.range.first, token.range.last + 1)
                }
            }
            TransformedText(result, OffsetMapping.Identity)
        }
    }
    val starts = remember(editor.value.text) {
        buildList {
            add(0)
            editor.value.text.forEachIndexed { index, c -> if (c == '\n') add(index + 1) }
        }
    }
    LaunchedEffect(editor.value.selection, layout, vertical.viewportSize, editor.wrap) {
        val measured = layout ?: return@LaunchedEffect
        // Returning to a document must not jump from the reading position to its old caret.
        if (vertical.viewportSize == 0 || buffer?.lastCursor == editor.value.selection) return@LaunchedEffect
        val cursor = measured.getCursorRect(editor.value.selection.end.coerceAtMost(measured.layoutInput.text.length))
        if (cursor.top < vertical.value) vertical.scrollTo(cursor.top.toInt())
        else if (cursor.bottom > vertical.value + vertical.viewportSize)
            vertical.scrollTo(cursor.bottom.toInt() - vertical.viewportSize)
        if (!editor.wrap) {
            if (cursor.left < horizontal.value) horizontal.scrollTo(cursor.left.toInt())
            else if (cursor.right > horizontal.value + horizontal.viewportSize)
                horizontal.scrollTo(cursor.right.toInt() - horizontal.viewportSize)
        }
        buffer?.lastCursor = editor.value.selection
    }
    Row(modifier.padding(vertical = 4.dp)) {
        Canvas(Modifier.width(46.dp).fillMaxHeight().background(colors.surfaceContainer)) {
            val lines = layout ?: return@Canvas
            val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = colors.onSurfaceVariant.toArgb()
                textSize = 11.sp.toPx()
                textAlign = Paint.Align.RIGHT
            }
            val top = lines.getLineStart(lines.getLineForVerticalPosition(vertical.value.toFloat()))
            val first = starts.binarySearch(top).let { if (it >= 0) it else -it - 1 }
            for (i in first until starts.size) {
                val start = starts[i]
                if (start > lines.layoutInput.text.length) break
                val y = lines.getLineBaseline(lines.getLineForOffset(start)) - vertical.value
                if (y > size.height + paint.textSize) break
                if (y >= 0) drawContext.canvas.nativeCanvas.drawText((i + 1).toString(), size.width - 5.dp.toPx(), y, paint)
            }
        }
        BasicTextField(editor.value, { if (!readOnly || it.text == editor.value.text) editor.change(it) },
            modifier = Modifier.weight(1f).fillMaxHeight().padding(start = 6.dp).verticalScroll(vertical)
                .then(if (editor.wrap) Modifier else Modifier.horizontalScroll(horizontal)),
            readOnly = readOnly || editor.saving, onTextLayout = { layout = it }, visualTransformation = syntax,
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
            cursorBrush = SolidColor(colors.primary),
            textStyle = TextStyle(color = colors.onSurface, fontFamily = FontFamily.Monospace, fontSize = 14.sp, lineHeight = 21.sp))
    }
}
