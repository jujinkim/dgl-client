package kim.jujin.dglc.ui

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier

// JVM reference renderer only. The desktop application uses GPUI.
@Composable internal actual fun rememberVibeExit(): () -> Unit = {}
@Composable internal actual fun VibeBack(enabled: Boolean, back: () -> Unit) = Unit
@Composable internal actual fun VibeFilePreview(file: kim.jujin.dglc.PreviewReference, host: String, close: () -> Unit,
    load: suspend () -> kim.jujin.dglc.PreviewContent) = Unit
@Composable internal actual fun VibeCodeField(buffer: VibeBuffer, modifier: Modifier, readOnly: Boolean) {
    val editor = buffer.editor
    androidx.compose.foundation.text.BasicTextField(editor.value, editor::change, modifier, readOnly = readOnly)
}
