package kim.jujin.dglc.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*

private const val RecentTools = 5

internal sealed interface VibeChatRow {
    val id: Any

    data class Message(val message: VibeMessage) : VibeChatRow {
        override val id get() = message.seq
    }

    data class Tools(val anchor: Long, val older: List<VibeMessage>, val open: Boolean) : VibeChatRow {
        override val id get() = "tools:$anchor"
        val count get() = older.size + RecentTools
    }
}

/** Keep original event keys and individual lazy rows, including an output the reader is inspecting. */
internal fun vibeChatRows(
    messages: List<VibeMessage>, query: String = "", unfolded: Set<Long> = emptySet(), expanded: Set<Long> = emptySet(),
): List<VibeChatRow> = buildList {
    var start = 0
    while (start < messages.size) {
        val first = messages[start]
        if (query.isNotEmpty() || first.role != "tool" || first.exchange != null) {
            if (query.isEmpty() || first.body.contains(query, true)) add(VibeChatRow.Message(first))
            start++
            continue
        }
        var end = start + 1
        while (end < messages.size && messages[end].role == "tool" && messages[end].exchange == null) end++
        if (end - start > RecentTools) {
            // Loading older pages may add tools before the original anchor.
            val anchor = if (unfolded.isEmpty()) null else messages.subList(start, end).firstOrNull { it.seq in unfolded }
            val older = messages.subList(start, end - RecentTools)
            add(VibeChatRow.Tools(anchor?.seq ?: first.seq, older, anchor != null))
            if (anchor == null) {
                if (expanded.isNotEmpty()) for (msg in older) if (msg.seq in expanded) add(VibeChatRow.Message(msg))
                start = end - RecentTools
            }
        }
        while (start < end) add(VibeChatRow.Message(messages[start++]))
    }
}

// Only the matching task can describe the historical effort. A fallback may have changed it.
internal fun VibeMessage.toolAuthor(tasks: List<VibeTask>): String {
    if (task.isEmpty() || model.isEmpty() || agent.isEmpty()) return author
    val record = tasks.firstOrNull { it.id == task } ?: return author
    val effort = listOf(record.profile, record.origin)
        .filter { it.str("agent") == agent && it.str("model") == model }
        .map { it.str("effort").trim() }.distinct().singleOrNull()
    return if (effort.isNullOrEmpty()) author else "$author · $effort"
}

@Composable internal fun ToolGroup(run: VibeChatRow.Tools, connected: Boolean, toggle: (() -> Unit)? = null) {
    val colors = MaterialTheme.colorScheme
    val label = tr("vibe.tools_used", run.count)
    val action = if (run.open) "common.collapse" else "common.expand"
    val control = if (toggle == null) Modifier else Modifier.clickable(
        role = Role.Button, onClickLabel = t(action), onClick = toggle,
    )
    Column(Modifier.fillMaxWidth().then(control).padding(vertical = 4.dp)) {
        Row(Modifier.heightIn(min = 32.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            if (toggle != null) UiGlyph(if (run.open) UiIcons.chevronDown else UiIcons.chevronRight,
                Modifier.requiredSize(16.dp), colors.onSurfaceVariant)
            Text(label, fontSize = 12.sp, lineHeight = 16.sp, color = colors.onSurfaceVariant, fontWeight = FontWeight.SemiBold)
        }
        if (!run.open) {
            val states = listOf("failed", "declined", "waiting", "running").mapNotNull { state ->
                val count = run.older.count { it.toolState(connected) == state }
                if (count == 0) return@mapNotNull null
                val key = if (state == "waiting") "vibe.waiting" else statusStyle(state)!!.second
                "${t(key)} $count"
            }
            if (states.isNotEmpty()) Text(states.joinToString(" · "), Modifier.padding(start = 20.dp),
                fontSize = 12.sp, lineHeight = 16.sp, color = colors.onSurface)
        }
    }
}
