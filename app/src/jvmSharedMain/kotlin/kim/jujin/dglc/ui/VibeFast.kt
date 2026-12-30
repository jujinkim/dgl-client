package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** What the host knows about one provider. Only the provider's own confirmation sets [applied]. */
@Serializable internal data class VibeFast(
    val models: List<String> = emptyList(),
    val enabled: Boolean = false,
    val applied: Boolean? = null,
    val pending: Boolean = false,
    /** The provider paused it for now. Older runners never say so. */
    val cooldown: Boolean = false,
    val model: String = "",
    val session: String = "",
)

/** The model of the current turn. Between turns it is [main], the one chosen for the main agent. */
private fun VibeFast.usedModel(main: String) = model.ifEmpty { main }

internal data class FastAgent(val agent: String, val state: VibeFast, val on: Boolean) {
    /** What the saved choice means right now. [model] is the main agent's, or empty for another provider. */
    fun note(model: String, running: Boolean): String {
        val used = state.usedModel(model)
        return when {
            state.models.isEmpty() -> t("vibe.fast_unavailable")
            on && used.isNotEmpty() && used !in state.models -> tr("vibe.fast_model", used)
            on -> t(when {
                state.applied == true -> "vibe.fast_applied"
                state.cooldown -> "vibe.fast_cooldown"
                state.applied == false -> "vibe.fast_waiting"
                state.pending -> "vibe.fast_next"
                running && state.model.isNotEmpty() -> "vibe.fast_checking"
                else -> "vibe.fast_ready"
            })
            state.applied == true || state.pending -> t("vibe.fast_ending")
            else -> ""
        }
    }
}

private val fastAgents = listOf("Codex", "Claude", "Agy", "Grok")

/** Bills separately, so the first use on a host has to be confirmed. It never covers another provider. */
private fun needsConsent(agent: String) = agent == "Claude"

/** Each host can use another account, so an accepted notice belongs to one host and one provider. */
internal fun AppModel.agreeVibeFast(host: String, agent: String): Boolean = runCatching {
    modify {
        val agreed = it.preferences.vibeFastConsent
        val agents = agreed[host].orEmpty()
        if (agent in agents) it
        else it.copy(preferences = it.preferences.copy(vibeFastConsent = agreed + (host to agents + agent)))
    }
}.onFailure { vibe.warning = tr("app.settings_save_failed", it.message.orEmpty()) }.isSuccess

internal fun JsonObject?.fastOn(agent: String) = this?.get("fast").getField(agent) == JsonPrimitive(true)

/** The options without a provider's choice. An empty rest means that nothing was chosen. */
internal fun JsonObject.withFast(agents: Map<String, JsonElement>): JsonObject? =
    JsonObject(if (agents.isEmpty()) this - "fast" else this + ("fast" to JsonObject(agents))).takeIf { it.isNotEmpty() }

/** The choices of a first message. A provider that lost Fast mode must not block sending. */
internal fun VibeHostOverview.supportedOptions(options: JsonObject): JsonObject? {
    val chosen = options["fast"] as? JsonObject ?: return options
    return options.withFast(chosen.filter { (agent, on) ->
        on == JsonPrimitive(true) && fast[agent]?.models?.isNotEmpty() == true
    })
}

/** Mirrors the core, which compares every field with the snapshot that offered the control. */
internal fun VibeHostOverview.fastRequest(agent: String, on: Boolean): JsonObject? {
    val state = fast[agent] ?: return null
    val chat = conversations.find { it.id == conversation } ?: return null
    if (chat.archived != 0 || status == "stopping" || running && run.isEmpty() ||
        state.models.isEmpty() && (on || !state.enabled)) return null
    return command("fast", "project" to project, "conversation" to conversation, "agent" to agent,
        "enabled" to on, "run" to if (running) run else "", "session" to state.session)
}

/** Providers with Fast mode, and those that lost it while it was still turned on. */
internal val VibeMemory.fastChoices: List<FastAgent> get() = if (loadingPage) emptyList() else fastAgents.mapNotNull { agent ->
    val state = overview.fast[agent] ?: VibeFast()
    val on = if (overview.conversation.isEmpty()) initialOptions.fastOn(agent) else state.enabled
    FastAgent(agent, state, on).takeIf { on || state.models.isNotEmpty() }
}

/** The model chosen for the main agent, or empty when that is another provider. */
private fun VibeMemory.fastMainModel(agent: String) =
    composerChoice.takeIf { it.str("agent").equals(agent, ignoreCase = true) }.str("model")

/**
 * Everything a cost notice was opened for. The answer only counts while all of it is the same.
 * The version is left out on purpose, as every piece of a streaming answer changes it.
 */
private data class FastTarget(
    val host: String, val key: String, val source: ClientConnection, val generation: Long,
    /** Names the chat, run and session. A new chat has none yet, but its options and text. */
    val request: JsonObject?, val options: JsonObject?, val text: String,
    val usedModel: String, val mainModel: String,
)

/** Where Fast mode of a separately billed provider would be turned on right now. Otherwise it [refuse]s with the reason. */
private inline fun VibeMemory.fastTarget(agent: String, refuse: (String) -> Nothing): FastTarget {
    val draft = overview.conversation.isEmpty()
    val source = source(host)
    if (!canSubmit || source == null || project == null) refuse(t("vibe.stale"))
    val fast = overview.fast[agent]
    if (fast == null || fast.models.isEmpty()) refuse(t("vibe.fast_unavailable"))
    val main = fastMainModel(agent)
    val used = fast.usedModel(main)
    if (used.isNotEmpty() && used !in fast.models) refuse(tr("vibe.fast_model", used))
    val request = if (draft) null else overview.fastRequest(agent, true) ?: refuse(t("vibe.stale"))
    return FastTarget(host, key, source, source.generation, request, initialOptions,
        if (draft) drafts[key]?.text.orEmpty() else "", used, main)
}

internal fun VibeMemory.chooseFast(agent: String, on: Boolean) {
    val draft = overview.conversation.isEmpty()
    val request = if (draft) null else overview.fastRequest(agent, on)
    if (!canSubmit || !draft && request == null || draft && on && overview.fast[agent]?.models.isNullOrEmpty()) {
        warning = t("vibe.stale")
        return
    }
    fun apply() {
        if (draft) chooseDraftFast(agent, on) else submit(checkNotNull(request))
    }
    if (!on || !needsConsent(agent)) return apply()
    val target = fastTarget(agent) { warning = it; return }
    if (fastAgreed(host, agent)) return apply()
    ask(t("vibe.fast_claude_on"), context = t("vibe.fast_claude")) {
        // Nothing is saved or sent unless the notice still belongs to what is open now.
        val now = fastTarget(agent) { reason -> warning = reason; return@ask }
        if (now != target) warning = t("vibe.stale")
        else if (agreeFast(target.host, agent)) apply()
    }
}

// Same outline as the shared UI icons.
private val bolt: ImageVector by lazy {
    ImageVector.Builder("Fast", 24.dp, 24.dp, 24f, 24f).apply {
        addPath(PathParser().parsePathString("M13 3L5 13.5H11L10 21L19 10H13Z").toNodes(), fill = null,
            stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f, strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round)
    }.build()
}

/** Hidden until a provider with Fast mode has been found. */
@Composable internal fun VibeMemory.FastChip() {
    val choices = fastChoices
    if (choices.isEmpty()) return
    var open by remember(key) { mutableStateOf(false) }
    val colors = MaterialTheme.colorScheme
    val any = choices.any { it.on }
    val name = t("vibe.fast_mode")
    val states = choices.joinToString(" · ") { "${agentName(it.agent)} ${t(if (it.on) "vibe.on" else "vibe.off")}" }
    val tint = if (any) colors.primary else colors.onSurface
    Box {
        Column(Modifier.sizeIn(minWidth = VibeTarget, minHeight = VibeTarget)
            .clickable(role = Role.Button) { open = true }
            .semantics {
                contentDescription = name
                stateDescription = states
                if (any) selected = true
            }.padding(vertical = 4.dp).background(if (any) colors.secondaryContainer else Color.Transparent)
            .padding(horizontal = 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
            Icon(bolt, null, Modifier.size(18.dp), tint = tint)
            Text(t("vibe.fast"), fontSize = 11.sp, lineHeight = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = tint, fontWeight = if (any) FontWeight.SemiBold else FontWeight.Medium)
        }
        DropdownMenu(open, onDismissRequest = { open = false }, modifier = Modifier.widthIn(max = 336.dp).heightIn(max = 440.dp)) {
            FastMenu { open = false }
        }
    }
}

/** [close] makes way for the cost notice, which lies over the page. */
@Composable internal fun VibeMemory.FastMenu(close: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    @Composable fun small(text: String) = Text(text, fontSize = 12.sp, lineHeight = 17.sp, color = colors.onSurfaceVariant)
    Column(Modifier.padding(horizontal = VibeInset), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(t("vibe.fast_mode"), Modifier.semantics { heading() }, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
        Text(t("vibe.fast_hint"), fontSize = 13.sp, lineHeight = 18.sp)
        for (choice in fastChoices) {
            val (agent, state, on) = choice
            val note = choice.note(fastMainModel(agent), running)
            val usable = canSubmit && (overview.conversation.isEmpty() || overview.fastRequest(agent, !on) != null)
            fun choose() {
                chooseFast(agent, !on)
                if (prompt != null) close()
            }
            // Without support there is nothing to turn on, only a leftover choice to take back.
            val gone = state.models.isEmpty()
            Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                .background(if (on && !gone) colors.secondaryContainer else colors.surfaceContainer)
                .border(1.dp, if (on) colors.primary else colors.outlineVariant)
                .then(if (gone) Modifier else Modifier.toggleable(on, enabled = usable, role = Role.Switch) { choose() })
                .padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AgentLogo(agent)
                Column(Modifier.weight(1f)) {
                    Text(agentName(agent), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold)
                    if (note.isNotEmpty()) small(note)
                }
                if (gone) VAction(t("vibe.fast_off"), enabled = usable) { choose() }
                else AccentSwitch(on, onCheckedChange = null, enabled = usable)
            }
        }
        small(t("vibe.fast_cost"))
        small(t("vibe.fast_scope"))
    }
}
