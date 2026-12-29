package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.coroutines.delay
import kotlinx.serialization.Serializable
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

// Tokens and remaining quota of every agent on a host, always side by side.

private val resetTime = DateTimeFormatter.ofPattern("HH:mm", Locale.ROOT)
private val resetDateTime = DateTimeFormatter.ofPattern("MM/dd HH:mm", Locale.ROOT)

private fun withClock(label: String, seconds: Double, nowMs: Long): String {
    if (!seconds.isFinite() || seconds <= 0 || seconds >= Long.MAX_VALUE / 1000.0) return label
    val zone = ZoneId.systemDefault()
    val time = Instant.ofEpochMilli((seconds * 1000).toLong()).atZone(zone)
    val today = Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate()
    val format = if (time.toLocalDate() == today) resetTime else resetDateTime
    return "$label · ${time.format(format)}"
}

/** Input includes the cached part. */
@Serializable internal data class VibeTokens(val input: Long = 0, val cached: Long = 0, val output: Long = 0) {
    val label get() = tr("vibe.usage_cached", formatTokens(input), formatTokens(cached), formatTokens(output))
}

/** Mirrors Rust `VibeLimit`. */
@Serializable internal data class VibeLimit(
    val window: String = "",
    val used: Double = 0.0,
    val resetsAt: Double? = null,
    val scope: String = "",
) {
    val limit get() = UsageLimit(window, if (window == "credits") t("vibe.credits") else null, used,
        resets_at = resetsAt?.takeIf { it > 0 }?.toLong())
    val remaining get() = if (used.isFinite()) (100 - used).coerceIn(0.0, 100.0) else 0.0
    /** The last bit of an allowance is never rounded to nothing. */
    val percent get() = agentPercentText(if (remaining > 0) maxOf(1.0, remaining) else 0.0)
    val windowOrder get() = when (window) {
        "five_hour" -> 0
        "seven_day" -> 1
        else -> 2
    }
    fun resetLabel(nowMs: Long): String? = limit.resetsInS(nowMs)?.let {
        withClock(tr("agent_status.limit.resets_in", formatDurationS(it)), resetsAt ?: return null, nowMs)
    }
}

@Serializable internal data class VibeUsage(
    val agent: String = "",
    val limits: List<VibeLimit> = emptyList(),
    val sampled: Double = 0.0,
    val blocked: Double = 0.0,
    val blockedModels: List<String> = emptyList(),
    val chat: VibeTokens? = null,
    val hours: VibeTokens? = null,
    val week: VibeTokens? = null,
) {
    /** One limit for every window: the model family with the least left. */
    val tightest get() = limits.groupBy { it.window }.values.map { group -> group.minBy { it.remaining } }
        .sortedBy { it.windowOrder }
    val cardLimits get() = limits.groupBy { it.scope }.entries.sortedBy { it.key.isNotEmpty() }
        .flatMap { group -> group.value.sortedBy { it.windowOrder } }

    /** Seconds until the provider accepts this agent again, null if it does now. */
    fun blockedFor(nowMs: Long): Long? = (blocked.toLong() - nowMs / 1000).takeIf { blocked > 0 && it > 0 }

    fun retry(nowMs: Long): String? = blockedFor(nowMs)?.let { wait ->
        (blockedModels.joinToString().takeIf(String::isNotEmpty)?.plus("  ").orEmpty()) +
            withClock(tr("vibe.usage_blocked", formatDurationS(wait)), blocked, nowMs)
    }
}

/** A dock beside the work on a wide screen, a sheet or dialog everywhere else. */
internal fun VibeMemory.showUsage(id: String = host) {
    if (tabs.wide && !onHome) docks.inspect(Usage, null)
    else { usageHost = id; go(Usage) }
}

/** A reading is no action. It keeps Send, the draft and the selection as they are. */
internal fun VibeMemory.refreshUsage(id: String) {
    val state = hosts[id]?.takeIf { it.connected && !it.busy } ?: return
    val client = source(id) ?: return
    if (runCatching { client.vibeRequest(state.version, command("usage").toString()) }.isSuccess) refresh++
}

@Composable private fun clock(): State<Long> = produceState(System.currentTimeMillis()) {
    while (true) { delay(30_000); value = System.currentTimeMillis() }
}

@Composable private fun remainingColor(limit: VibeLimit): Color =
    if (limit.remaining <= 10) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface

/** Every agent in one row, whichever of them is running. */
@Composable internal fun VibeMemory.UsageStrip(id: String, modifier: Modifier = Modifier) {
    val state = hosts[id] ?: return
    if (state.usage.isEmpty()) return
    val now by clock()
    val spoken = t("vibe.usage") + ": " + state.usage.joinToString { usage ->
        listOfNotNull(agentName(usage.agent), usage.retry(now)).plus(usage.tightest.map {
            listOfNotNull(it.limit.title(), tr("vibe.usage_left", it.percent), it.resetLabel(now)).joinToString(" ")
        }).joinToString(" ")
    }
    Row(modifier.fillMaxWidth().heightIn(min = VibeTarget)
        .clickable(role = Role.Button) { showUsage(id) }
        .clearAndSetSemantics {
            contentDescription = spoken
            role = Role.Button
            onClick { showUsage(id); true }
        }.padding(horizontal = 6.dp, vertical = 3.dp), verticalAlignment = Alignment.CenterVertically) {
        // The HUD counts what is used. Say that this counts down.
        VLabel(t("vibe.usage_remaining"))
        for (usage in state.usage) {
            Column(Modifier.weight(1f).padding(start = 6.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                StripLine(agentName(usage.agent), MaterialTheme.colorScheme.onSurfaceVariant)
                val wait = usage.blockedFor(now)
                if (wait != null) StripLine("× ${formatDurationS(wait)}", MaterialTheme.colorScheme.error)
                // Two windows, or the one that outlasts the block.
                val limits = if (wait == null) usage.tightest.take(2) else usage.tightest.filter { it.remaining > 0 }.takeLast(1)
                for (limit in limits) StripLine("${limit.limit.title()} ${limit.percent}%", remainingColor(limit))
                if (wait == null && limits.isEmpty()) StripLine("–", MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable private fun StripLine(text: String, color: Color) = Text(text, fontSize = 12.sp, lineHeight = 16.sp,
    maxLines = 1, softWrap = false, overflow = TextOverflow.Ellipsis, color = color)

/** Every host has its own accounts, so Home shows them apart. */
@Composable internal fun VibeMemory.HomeUsage() {
    val shown = hosts.filterValues { it.connected && it.usage.isNotEmpty() }.keys.sorted()
    for (id in shown) {
        if (shown.size > 1) VLabel(clients[id]?.host?.alias ?: id, Modifier.padding(start = VibeInset, top = 4.dp))
        UsageStrip(id)
        HorizontalDivider()
    }
}

@Composable private fun UsageCard(usage: VibeUsage, checking: Boolean, chat: Boolean, now: Long) {
    val colors = MaterialTheme.colorScheme
    VGroup(edge = if (usage.blockedFor(now) != null) colors.error else Color.Transparent) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(agentName(usage.agent), Modifier.weight(1f).semantics { heading() }, fontSize = 14.sp,
                fontWeight = FontWeight.SemiBold)
            val age = now / 1000 - usage.sampled.toLong()
            if (checking) VLabel(t("vibe.usage_checking"))
            else if (usage.sampled > 0 && age >= 60) VLabel(tr("vibe.usage_checked", formatDurationS(age)))
        }
        usage.retry(now)?.let { Text(it, fontSize = 13.sp, color = colors.error) }
        if (usage.limits.isEmpty() && !checking) VLabel(t("vibe.usage_none"))
        val limits = usage.cardLimits
        limits.forEachIndexed { index, limit ->
            // AGY has one pair of windows for every model family.
            if (limit.scope.isNotEmpty() && limit.scope != limits.getOrNull(index - 1)?.scope) VLabel(limit.scope)
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(limit.limit.title(), Modifier.weight(1f), fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(tr("vibe.usage_left", limit.percent), fontSize = 13.sp, color = remainingColor(limit))
            }
            limit.resetLabel(now)?.let { Text(it, fontSize = 12.sp, lineHeight = 16.sp, color = colors.onSurfaceVariant) }
            Gauge(limit.remaining / 100, color = gaugeColor(limit.used))
        }
        for ((label, spent) in listOf("vibe.usage_chat" to usage.chat.takeIf { chat },
            "vibe.usage_hours" to usage.hours, "vibe.usage_week" to usage.week)) if (spent != null) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(t(label), fontSize = 12.sp, lineHeight = 17.sp)
                Text(spent.label, fontSize = 12.sp, lineHeight = 17.sp, color = colors.onSurfaceVariant)
            }
        }
    }
}

@Composable internal fun VibeMemory.UsagePanel(id: String) {
    val state = hosts[id] ?: VibeHostOverview()
    val now by clock()
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(VibeInset),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (usage in state.usage) UsageCard(usage, usage.agent in state.checkingUsage,
            !onHome && state.conversation.isNotEmpty(), now)
        Text(t(if (state.usage.isEmpty()) "vibe.usage_empty" else "vibe.usage_note"), fontSize = 12.sp,
            lineHeight = 17.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
