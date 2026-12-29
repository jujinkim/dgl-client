package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.IssueSeverity
import kim.jujin.dglc.core.*
import java.time.*
import java.time.format.*
import java.util.Locale

internal data class CompletedAt(val date: String, val time: String, val full: String)

/** The device's local time. The year is only shown when it is not the current one. An unknown time stays empty. */
internal fun completedAt(
    seconds: Double?, now: Long = System.currentTimeMillis(), zone: ZoneId = ZoneId.systemDefault(),
    language: UiLanguage = I18n.language,
): CompletedAt? {
    if (seconds == null || !seconds.isFinite() || seconds <= 0) return null
    return runCatching {
        val at = Instant.ofEpochMilli((seconds * 1000).toLong()).atZone(zone)
        val thisYear = at.year == Instant.ofEpochMilli(now).atZone(zone).year
        fun text(pattern: String) = DateTimeFormatter.ofPattern(pattern, Locale.ROOT).format(at)
        CompletedAt(text(if (thisYear) "MM.dd" else "yy.MM.dd"), text("HH:mm"),
            DateTimeFormatter.ofLocalizedDateTime(FormatStyle.FULL, FormatStyle.SHORT)
                .withLocale(Locale.forLanguageTag(language.code)).format(at))
    }.getOrNull()
}

/** Every state has a shape of its own, so none depends on color alone. */
internal enum class ChatMark(val label: String) {
    Running("vibe.running"), Done("vibe.done"), Waiting("vibe.waiting"), Queued("vibe.queued"),
    Failed("vibe.failed"), Stopped("vibe.stopped"), Stopping("vibe.stopping")
}

/** Without a connection nobody knows whether a request still runs. */
internal fun chatMark(status: String?, connected: Boolean): ChatMark? = when (status) {
    "running" -> ChatMark.Running.takeIf { connected }
    "waiting" -> ChatMark.Waiting.takeIf { connected }
    "queued" -> ChatMark.Queued.takeIf { connected }
    "stopping" -> ChatMark.Stopping.takeIf { connected }
    "done" -> ChatMark.Done
    "failed" -> ChatMark.Failed
    "stopped" -> ChatMark.Stopped
    else -> null
}

internal val ChatMarkSize = 10.dp

/** All marks share one box. An outline is drawn inside its edge, which keeps the ring as large as the filled circle. */
@Composable internal fun ChatMarkShape(mark: ChatMark?) {
    if (mark == null) {
        Spacer(Modifier.size(ChatMarkSize))
        return
    }
    val colors = MaterialTheme.colorScheme
    val color = when (mark) {
        ChatMark.Failed -> colors.error
        ChatMark.Waiting -> issueColor(IssueSeverity.Caution)
        ChatMark.Running, ChatMark.Stopping -> colors.primary
        else -> colors.onSurfaceVariant
    }
    val label = t(mark.label)
    Canvas(Modifier.size(ChatMarkSize).semantics { contentDescription = label }) {
        val line = 1.5.dp.toPx()
        val inset = line / 2
        val radius = size.minDimension / 2
        val inner = Size(size.width - line, size.height - line)
        when (mark) {
            ChatMark.Running -> drawCircle(color, radius, center)
            ChatMark.Done -> drawCircle(color, radius - inset, center, style = Stroke(line))
            ChatMark.Waiting -> drawPath(diamond(0f), color)
            ChatMark.Queued -> drawPath(diamond(line), color, style = Stroke(line))
            ChatMark.Stopped -> drawRect(color, Offset(inset, inset), inner)
            ChatMark.Stopping -> drawRect(color, Offset(inset, inset), inner, style = Stroke(line))
            ChatMark.Failed -> {
                val end = size.width - line
                drawLine(color, Offset(line, line), Offset(end, end), line * 1.3f, StrokeCap.Round)
                drawLine(color, Offset(line, end), Offset(end, line), line * 1.3f, StrokeCap.Round)
            }
        }
    }
}

private fun DrawScope.diamond(inset: Float) = Path().apply {
    moveTo(size.width / 2, inset)
    lineTo(size.width - inset, size.height / 2)
    lineTo(size.width / 2, size.height - inset)
    lineTo(inset, size.height / 2)
    close()
}

/** Date and time need two lines where one would leave the title too little room. */
internal fun stacksCompletedAt(width: Dp, fontScale: Float) = width < 360.dp * fontScale.coerceAtLeast(1f)

/** A chat of the project list or of the archive. The time keeps its room and the title gives way. */
@Composable internal fun ChatRow(
    chat: VibeConversation, active: Boolean, draft: Boolean, connected: Boolean, stacked: Boolean,
    indent: Dp = VibeInset, click: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
        .background(if (active) colors.secondaryContainer else colors.surface)
        .semantics { selected = active }.clickable(role = Role.Button, onClick = click)
        .padding(start = indent, end = VibeInset, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        ChatMarkShape(chatMark(chat.status, connected))
        Column(Modifier.weight(1f)) {
            Text(chat.name, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (active) colors.primary else colors.onSurface,
                fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal)
            if (draft) VLabel(t("vibe.draft"), accent = true)
        }
        completedAt(chat.lastCompletedAt)?.let { at ->
            val spoken = tr("vibe.last_completed", at.full)
            Column(Modifier.clearAndSetSemantics { contentDescription = spoken }, horizontalAlignment = Alignment.End) {
                for (line in if (stacked) listOf(at.date, at.time) else listOf("${at.date} ${at.time}"))
                    // Fractional glyph advances can extend a pixel into the trailing inset.
                    Text(line, fontSize = 11.sp, lineHeight = 14.sp, maxLines = 1, softWrap = false,
                        overflow = TextOverflow.Visible, color = colors.onSurfaceVariant)
            }
        }
    }
}
