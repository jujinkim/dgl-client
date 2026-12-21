package kim.jujin.dglc.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.clickable
import androidx.compose.foundation.border
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.layout.IntrinsicMeasurable
import androidx.compose.ui.layout.IntrinsicMeasureScope
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Measurable
import androidx.compose.ui.layout.MeasurePolicy
import androidx.compose.ui.layout.MeasureResult
import androidx.compose.ui.layout.MeasureScope
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.Constraints
import androidx.compose.foundation.layout.*
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kim.jujin.dglc.core.t

/**
 * A finished long-press selection or a tapped link. [target] is the bridge's input target when that
 * pane was the input pane, [url] a validated leading http(s) link, [bounds] the selection's
 * visible rows in terminal-view pixels, and [lineBreaks] whether its copied text has line breaks.
 * [start] and [end] attach the drag handles; null while that end's row is off screen.
 */
data class TerminalSelection(val pane: String, val target: String?, val url: String?, val bounds: Rect,
    val lineBreaks: Boolean = false, val start: TerminalSelectionHandle? = null, val end: TerminalSelectionHandle? = null,
    val fileCandidate: String? = null, val previewTarget: String? = null, val linkTap: Boolean = false)

/** Where a handle attaches in terminal-view pixels: the selection edge [x] and that row's [top] and [bottom]. */
data class TerminalSelectionHandle(val x: Float, val top: Float, val bottom: Float)

/** Handle drop size and its touch target, which extends away from the text. */
internal val SelectionHandleSize = 22.dp
internal val SelectionHandleTouch = 44.dp

/**
 * A text selection handle: a drop whose point touches the selection edge, toward the text.
 * Placed in a [SelectionHandleTouch] box whose top corner at that edge is the attachment point.
 */
@Composable internal fun TerminalSelectionHandleMark(start: Boolean, color: Color) {
    val shape = if (start) RoundedCornerShape(topStartPercent = 50, topEndPercent = 0, bottomEndPercent = 50, bottomStartPercent = 50)
        else RoundedCornerShape(topStartPercent = 0, topEndPercent = 50, bottomEndPercent = 50, bottomStartPercent = 50)
    Box(Modifier.size(SelectionHandleTouch), contentAlignment = if (start) Alignment.TopEnd else Alignment.TopStart) {
        Box(Modifier.size(SelectionHandleSize).background(color, shape))
    }
}

/**
 * Copy, paste and link actions for a terminal selection. It never takes focus, so the terminal
 * keeps the IME. A null [paste] hides paste for panes other than the input pane, and a null
 * [copyWithoutLineBreaks] hides that copy for a selection without line breaks. A link tap
 * has no selected text and shows the entire destination for review.
 */
@Composable internal fun TerminalSelectionMenu(url: String?, linkTap: Boolean, paste: (() -> Unit)?, pasteEnabled: Boolean,
    copy: () -> Unit, copyWithoutLineBreaks: (() -> Unit)?, openLink: () -> Unit, copyLink: () -> Unit,
    file: String? = null, preview: (() -> Unit)? = null) {
    val title = t(when {
        !linkTap -> "terminal.selection_menu"
        url != null -> "terminal.open_link"
        else -> "preview.open"
    })
    Surface(modifier = Modifier.semantics { paneTitle = title }, shadowElevation = 8.dp,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
        Column(Modifier.widthIn(min = 160.dp, max = 320.dp).width(IntrinsicSize.Max).focusProperties { canFocus = false }) {
            val destination = url ?: file
            if (destination != null) {
                val address = if (linkTap) Modifier.heightIn(max = 120.dp).verticalScroll(rememberScrollState()) else Modifier
                Text(destination, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = if (linkTap) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis,
                    modifier = address.padding(horizontal = 12.dp, vertical = 8.dp))
                HorizontalDivider()
            }
            if (!linkTap) {
                if (copyWithoutLineBreaks == null) SelectionAction(t("terminal.copy"), copy)
                else CopyActions(copy, copyWithoutLineBreaks)
            }
            if (preview != null) SelectionAction(t("preview.open"), preview)
            if (!linkTap && paste != null) SelectionAction(t("common.paste"), paste, pasteEnabled)
            if (url != null) {
                SelectionAction(t("terminal.open_link"), openLink)
                SelectionAction(t("terminal.copy_link"), copyLink)
            } else if (linkTap && file != null) SelectionAction(t("preview.copy"), copyLink)
        }
    }
}

@Composable private fun SelectionAction(label: String, onClick: () -> Unit, enabled: Boolean = true) {
    Row(Modifier.fillMaxWidth().height(48.dp).focusProperties { canFocus = false }
        .clickable(enabled = enabled, role = Role.Button, onClick = onClick).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Text(label, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) 1f else .38f))
    }
}

/**
 * Copy with a compact line-break-free copy at the end of its row. When the menu is too narrow
 * for both, the second copy becomes its own row below.
 */
@Composable private fun CopyActions(copy: () -> Unit, copyWithoutLineBreaks: () -> Unit) {
    val label = t("terminal.copy_without_line_breaks")
    Layout(content = {
        SelectionAction(t("terminal.copy"), copy)
        Box(Modifier.height(48.dp).focusProperties { canFocus = false }
            .clickable(role = Role.Button, onClick = copyWithoutLineBreaks)
            .semantics { contentDescription = label }.padding(horizontal = 8.dp),
            contentAlignment = Alignment.Center) {
            Text(t("terminal.no_line_breaks"), style = MaterialTheme.typography.labelMedium, maxLines = 1,
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.border(1.dp, MaterialTheme.colorScheme.outline, RoundedCornerShape(12.dp))
                    .padding(horizontal = 10.dp, vertical = 4.dp))
        }
        SelectionAction(label, copyWithoutLineBreaks)
    }, measurePolicy = object : MeasurePolicy {
        override fun MeasureScope.measure(measurables: List<Measurable>, constraints: Constraints): MeasureResult {
            val (row, compact, separate) = measurables
            val loose = constraints.copy(minWidth = 0, minHeight = 0)
            val button = compact.measure(loose)
            val inline = row.maxIntrinsicWidth(button.height) + button.width
            val width = if (constraints.hasBoundedWidth) constraints.maxWidth else inline
            return if (inline <= width) {
                val copyRow = row.measure(loose.copy(maxWidth = width - button.width))
                layout(width, maxOf(copyRow.height, button.height)) {
                    copyRow.place(0, 0); button.place(width - button.width, 0)
                }
            } else {
                val copyRow = row.measure(loose); val own = separate.measure(loose)
                layout(width, copyRow.height + own.height) { copyRow.place(0, 0); own.place(0, copyRow.height) }
            }
        }
        // The menu sizes itself to the inline arrangement; narrower constraints fall back to two rows.
        override fun IntrinsicMeasureScope.maxIntrinsicWidth(measurables: List<IntrinsicMeasurable>, height: Int) =
            measurables[0].maxIntrinsicWidth(height) + measurables[1].maxIntrinsicWidth(height)
        override fun IntrinsicMeasureScope.minIntrinsicWidth(measurables: List<IntrinsicMeasurable>, height: Int) =
            maxOf(measurables[0].minIntrinsicWidth(height), measurables[2].minIntrinsicWidth(height))
        override fun IntrinsicMeasureScope.maxIntrinsicHeight(measurables: List<IntrinsicMeasurable>, width: Int) =
            measurables[0].maxIntrinsicHeight(width) + measurables[2].maxIntrinsicHeight(width)
        override fun IntrinsicMeasureScope.minIntrinsicHeight(measurables: List<IntrinsicMeasurable>, width: Int) =
            measurables[0].minIntrinsicHeight(width)
    })
}
