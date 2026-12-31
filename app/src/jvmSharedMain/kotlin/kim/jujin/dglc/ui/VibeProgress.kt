package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.t
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonObject

// Bridge the frame between a local receipt and the next native snapshot.
// File reads, history paging, etc. must not look like a new turn.
internal fun VibeHostOverview.accepting(request: JsonObject) = copy(
    busy = true, busyAgent = request.str("agent"),
    progress = when (request.str("op")) {
        // What is added to a running request does not hide how far that is.
        "send" -> if (running) progress else VibeProgress("vibe.sending", animated = true)
        "restart", "revise", "decide" -> VibeProgress("vibe.sending", animated = true)
        "stop" -> VibeProgress("vibe.stopping", animated = true)
        else -> progress
    },
)

internal fun elapsedTurn(start: Double, now: Long): String? {
    if (!start.isFinite() || start <= 0) return null
    val ms = now - (start * 1000).toLong()
    if (ms < 0) return null
    return (ms / 60000).toString().padStart(2, '0') + ":" + (ms / 1000 % 60).toString().padStart(2, '0')
}

internal fun remainingDecision(deadline: Double, now: Long): String {
    val seconds = kotlin.math.ceil((deadline - now / 1000.0).coerceAtLeast(0.0)).toLong()
    return "↓ " + (seconds / 60).toString().padStart(2, '0') + ":" + (seconds % 60).toString().padStart(2, '0')
}

@Composable private fun TurnClock(start: Double?, deadline: Double?) {
    val now by produceState(System.currentTimeMillis(), start, deadline) {
        while (true) {
            value = System.currentTimeMillis()
            delay(1000)
        }
    }
    // Announce phase changes, not every second on the clock.
    val clock = deadline?.let { remainingDecision(it, now) } ?: start?.let { elapsedTurn(it, now) }
    clock?.let { VLabel(it, Modifier.clearAndSetSemantics {}) }
}

@Composable internal fun VibeMemory.ChatProgress(progress: VibeProgress, height: Dp) {
    val colors = MaterialTheme.colorScheme
    val compact = height < 280.dp
    val extra = if (compact && progress.deadline != null) progress.detail else progress.agents
    val label = t(progress.phase) + if (extra.isEmpty()) "" else "  ·  " + extra
    val target = when {
        progress.phase == "vibe.sending" || progress.phase == "vibe.stopping" -> null
        overview.approvals.isNotEmpty() -> Approval
        progress.phase == "vibe.wait_review" -> Changes
        else -> Tasks
    }
    val action = when (target) {
        Approval -> t("vibe.approval")
        Changes -> t("vibe.changes")
        else -> t("vibe.tasks")
    }
    val attention = target == Approval || target == Changes || progress.phase == "vibe.no_response"
    val surface = if (attention) colors.secondaryContainer else colors.surfaceContainer
    val ink = if (attention) colors.onSecondaryContainer else colors.primary
    if (height < 88.dp) {
        val track = Modifier.fillMaxWidth().height(4.dp).semantics { contentDescription = label }
        if (progress.animated) LinearProgressIndicator(track)
        else Box(track.background(ink))
        return
    }
    val open = if (target == null || (compact && !attention)) Modifier else Modifier.clickable(role = Role.Button, onClickLabel = action) {
        showScreen(target)
    }
    Row(Modifier.fillMaxWidth().background(surface).then(open)
        .heightIn(min = if (compact) 24.dp else VibeTarget).padding(horizontal = VibeInset),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (progress.animated) {
            LinearProgressIndicator(Modifier.width(40.dp).height(4.dp).clearAndSetSemantics {})
        } else UiGlyph(if (target == Approval) UiIcons.approval else UiIcons.tasks, tint = ink)
        Column(Modifier.weight(1f)) {
            Text(label, Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                color = ink, fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (!compact && progress.detail.isNotEmpty()) VLabel(progress.detail)
        }
        if (progress.started != null || progress.deadline != null) TurnClock(progress.started, progress.deadline)
        if (target != null && !compact) UiGlyph(UiIcons.chevronRight, tint = ink)
    }
}
