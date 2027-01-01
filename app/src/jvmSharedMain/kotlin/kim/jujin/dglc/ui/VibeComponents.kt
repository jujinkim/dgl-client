package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.t

internal val VibeInset = 12.dp
internal val VibeGap = 4.dp
internal val VibeTarget = 48.dp

internal enum class VActionStyle { Flat, Primary, Danger }

// Keep the full hit area even when the visual fill is inset.
@Composable internal fun VAction(
    label: String, selected: Boolean = false, modifier: Modifier = Modifier,
    style: VActionStyle = VActionStyle.Flat, enabled: Boolean = true, maxLines: Int = 1, click: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val (fill, onFill) = LocalAccentFill.current
    val primary = style == VActionStyle.Primary
    val foreground = when {
        !enabled -> colors.onSurface.copy(alpha = 0.5f)
        primary -> onFill
        style == VActionStyle.Danger -> colors.error
        selected -> colors.primary
        else -> colors.onSurface
    }
    val background = when {
        !enabled -> colors.surfaceContainer
        primary -> fill
        selected -> colors.secondaryContainer
        else -> Color.Transparent
    }
    Box(modifier.sizeIn(minWidth = VibeTarget, minHeight = VibeTarget)
        .semantics { if (selected) this.selected = true }
        .clickable(enabled = enabled, role = Role.Button, onClick = click)
        .padding(vertical = 4.dp)
        .background(background)
        .padding(horizontal = if (maxLines > 1) 6.dp else 9.dp, vertical = 3.dp),
        contentAlignment = Alignment.Center) {
        Text(label, fontSize = if (maxLines > 1) 13.sp else 14.sp, lineHeight = 17.sp,
            maxLines = maxLines, overflow = TextOverflow.Ellipsis,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
            color = foreground, fontWeight = if (selected || primary) FontWeight.SemiBold else FontWeight.Medium)
    }
}

@Composable internal fun VIcon(icon: ImageVector, description: String, selected: Boolean = false,
                              enabled: Boolean = true, modifier: Modifier = Modifier, click: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    IconButton(click, modifier.size(VibeTarget)
        .background(if (selected) colors.secondaryContainer else Color.Transparent)
        .semantics { if (selected) this.selected = true }, enabled = enabled) {
        Icon(icon, description, Modifier.size(20.dp), tint = if (selected) colors.primary else LocalContentColor.current)
    }
}

internal fun Modifier.activeTab(active: Boolean, accent: Color) = drawBehind {
    if (active) {
        val y = size.height - 1.dp.toPx()
        drawLine(accent, Offset(0f, y), Offset(size.width, y), 2.dp.toPx())
    }
}

@Composable internal fun VTab(label: String, selected: Boolean, modifier: Modifier = Modifier, toggle: Boolean = false, click: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Box(modifier.heightIn(min = VibeTarget).widthIn(min = VibeTarget)
        .activeTab(selected, colors.primary)
        .semantics { this.selected = selected }.clickable(role = if (toggle) Role.Button else Role.Tab, onClick = click)
        .padding(horizontal = 10.dp), contentAlignment = Alignment.Center) {
        Text(label, fontSize = 14.sp, lineHeight = 18.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = if (selected) colors.primary else colors.onSurface,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium)
    }
}

@Composable internal fun VStrip(content: @Composable RowScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)) {
        Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget).horizontalScroll(rememberScrollState())
            .padding(horizontal = VibeInset), horizontalArrangement = Arrangement.spacedBy(VibeGap),
            verticalAlignment = Alignment.CenterVertically, content = content)
        HorizontalDivider()
    }
}

@Composable internal fun VGroup(
    modifier: Modifier = Modifier, edge: Color = Color.Transparent,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)
        .drawBehind { drawLine(edge, Offset.Zero, Offset(0f, size.height), 4.dp.toPx()) }
        .padding(horizontal = VibeInset, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp), content = content)
}

@Composable internal fun VLabel(text: String, modifier: Modifier = Modifier, accent: Boolean = false) {
    Text(text, modifier, fontSize = 12.sp, lineHeight = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
        color = if (accent) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable internal fun VHeading(label: String, count: Int? = null, agent: String = "") {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().background(colors.surfaceContainer)
        .padding(VibeInset, 6.dp).semantics { heading() }, verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        AgentLogo(agent)
        Text(label, Modifier.weight(1f), fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold)
        count?.let { VLabel(it.toString(), accent = true) }
    }
    HorizontalDivider()
}

/** The mark of a status and the key of its name. */
internal fun statusStyle(status: String): Pair<String, String>? = when (status) {
    "failed" -> "×" to "vibe.failed"
    "running","working","creating" -> "●" to "vibe.running"
    "waiting" -> "◆" to "vibe.approval"
    "waiting_change" -> "◆" to "vibe.summary_waiting"
    "review" -> "±" to "vibe.review"
    "proposed" -> "◇" to "vibe.proposed"
    "queued" -> "○" to "vibe.queued"
    "done" -> "✓" to "vibe.done"
    "stopped" -> "■" to "vibe.stopped"
    "stopping" -> "■" to "vibe.stopping"
    "applied" -> "✓" to "vibe.applied"
    "clean" -> "✓" to "vibe.clean"
    "declined" -> "–" to "vibe.declined"
    else -> null
}

@Composable internal fun VStatus(status: String) {
    val (mark, k) = statusStyle(status) ?: return
    val p = MaterialTheme.colorScheme
    Text("$mark ${t(k)}",fontSize = 12.sp, lineHeight = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, color = when (mark) {
        "×" -> p.error
        "✓","○","–" -> p.onSurfaceVariant
        else -> p.primary
    })
}
