package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.t
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable internal sealed interface VibeBlock {
    @Serializable @SerialName("text")
    data class Text(val spans: List<VibeSpan>) : VibeBlock

    @Serializable @SerialName("code")
    data class Code(val language: String, val text: String) : VibeBlock

    @Serializable @SerialName("table")
    data class Table(val columns: List<VibeColumn>, val rows: List<List<List<VibeSpan>>>) : VibeBlock
}

@Serializable internal data class VibeSpan(
    val text: String,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val code: Boolean = false,
)

@Serializable internal data class VibeColumn(val align: String, val width: Int) {
    val cellWidth get() = (20 + width.coerceIn(8, 40) * 8).dp
    val alignment get() = when (align) {
        "center" -> TextAlign.Center
        "right" -> TextAlign.Right
        else -> TextAlign.Left
    }
}

internal fun styledSpans(spans: List<VibeSpan>, colors: ColorScheme) = buildAnnotatedString {
    for (span in spans) {
        withStyle(SpanStyle(
            fontWeight = if (span.bold) FontWeight.SemiBold else null,
            fontStyle = if (span.italic) FontStyle.Italic else null,
            fontFamily = if (span.code) FontFamily.Monospace else null,
            color = if (span.code) colors.primary else Color.Unspecified,
            background = if (span.code) colors.surfaceContainerHigh else Color.Unspecified,
        )) { append(span.text) }
    }
}

@Composable private fun MarkdownTable(table: VibeBlock.Table) {
    val colors = MaterialTheme.colorScheme
    // One scroller for all rows keeps the header and every column aligned.
    Column(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
        table.rows.forEachIndexed { i, row ->
            Row(Modifier.height(IntrinsicSize.Min)
                .then(if (i == 0) Modifier.background(colors.surfaceContainerHigh) else Modifier)) {
                row.forEachIndexed { j, spans ->
                    val column = table.columns[j]
                    Text(remember(spans, colors) { styledSpans(spans, colors) },
                        Modifier.width(column.cellWidth).fillMaxHeight()
                            .border(0.5.dp, colors.outlineVariant).padding(8.dp, 5.dp),
                        textAlign = column.alignment, fontSize = 13.sp, lineHeight = 18.sp,
                        fontWeight = if (i == 0) FontWeight.SemiBold else FontWeight.Normal)
                }
            }
        }
    }
}

@Suppress("DEPRECATION")
@Composable internal fun OutputBlock(language: String, text: String, tool: Boolean = false) {
    val clipboard = LocalClipboardManager.current
    Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer, RoundedCornerShape(6.dp))) {
        Row(Modifier.fillMaxWidth().padding(start = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            VLabel(language, Modifier.weight(1f))
            VAction(t(if (tool) "vibe.copy_tool" else "vibe.copy_code")) {
                clipboard.setText(AnnotatedString(text))
            }
        }
        SelectionContainer {
            Text(text.removeSuffix("\n"), Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())
                .widthIn(max = 4096.dp).padding(start = 10.dp, end = 10.dp, bottom = 8.dp),
                fontSize = 13.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace)
        }
    }
}

@Composable internal fun VibeMemory.Markdown(source: String, blocks: List<VibeBlock>, links: List<String>) {
    val colors = MaterialTheme.colorScheme
    val target = key
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (blocks.isEmpty()) SelectionContainer { Text(source, fontSize = 15.sp, lineHeight = 22.sp) }
        for (block in blocks) when (block) {
            is VibeBlock.Text -> SelectionContainer {
                Text(remember(block, colors) { styledSpans(block.spans, colors) }, fontSize = 15.sp, lineHeight = 22.sp)
            }
            is VibeBlock.Code -> OutputBlock(block.language, block.text)
            is VibeBlock.Table -> SelectionContainer { MarkdownTable(block) }
        }
        for (link in links) {
            Text(link, Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) {
                if (key == target) {
                    if (screen != VibeScreen.Files) go(VibeScreen.Files)
                    openFile(link)
                }
            }.padding(vertical = 12.dp), color = colors.primary, fontSize = 14.sp, lineHeight = 20.sp)
        }
    }
}
