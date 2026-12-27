package kim.jujin.dglc.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kim.jujin.dglc.ClientConnection
import kim.jujin.dglc.core.*
import kotlinx.serialization.json.*

private val providers = listOf("Codex", "Claude", "Agy", "Grok")
private fun JsonElement?.flag(key: String) = (getField(key) as? JsonPrimitive)?.booleanOrNull == true
private val JsonObject.collection get() = get("status_collection") as? JsonObject

/** The clicked agent is the only initial target, even if other agents already collect status. */
internal class HookReview(
    val token: String, val install: Boolean, val primary: JsonObject,
    others: List<JsonObject> = emptyList(),
) {
    val agent = primary.str("agent")
    val configs = listOf(primary) + others.filter {
        it.str("agent") != agent && it.flag(if (install) "supported" else "removable")
    }
    var targets by mutableStateOf(setOf(agent))
        private set
    var detailed by mutableStateOf(configs.filter { it.collection.flag("installed") }.map { it.str("agent") }.toSet())
        private set
    val statusAgents get() = if (install) detailed intersect targets else emptySet()
    val detailChoice get() = (agent in detailed).takeIf { install && primary.collection.flag("supported") }

    fun select(name: String, on: Boolean) {
        if (name != agent && configs.any { it.str("agent") == name })
            targets = if (on) targets + name else targets - name
    }

    fun collect(name: String, on: Boolean) {
        if (install && name in targets && configs.any { it.str("agent") == name && it.collection.flag("supported") })
            detailed = if (on) detailed + name else detailed - name
    }
}

@Composable internal fun AgentHookSettings(client: ClientConnection, dismiss: () -> Unit) {
    val setup by client.agentSetup.collectAsState()
    val preview = remember(setup) { setup?.let { runCatching { Json.parseToJsonElement(it).jsonObject }.getOrNull() } }
    val token = preview.str("token")
    val configs = (preview?.get("configs") as? JsonArray).orEmpty().filterIsInstance<JsonObject>()
    var review by remember(client, token) { mutableStateOf<HookReview?>(null) }
    var applying by remember(client) { mutableStateOf(false) }
    var changed by remember(client) { mutableStateOf(false) }
    var showEnvironment by remember(client, token) { mutableStateOf(false) }
    val generation = remember(client, token) { client.generation }
    val alias = client.host.alias
    review?.let { choice ->
        HookReviewDialog(choice, alias, { review = null }) {
            review = null
            if (client.generation != generation || client.agentSetup.value != setup) {
                applying = false
                changed = true
                client.configureAgents("inspect")
            } else {
                changed = false
                applying = true
                client.configureAgents(if (choice.install) "install" else "remove", choice.token,
                    choice.statusAgents, choice.targets)
            }
        }
        return
    }
    AlertDialog(onDismissRequest = dismiss, title = { Text(tr("agent.hooks_named", alias), maxLines = 2,
        overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleLarge) }, text = {
        Column(Modifier.fillMaxWidth().height(440.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(t("agent.install_description"), style = MaterialTheme.typography.bodyMedium)
            if (changed) Text(t("agent.check_again"), color = MaterialTheme.colorScheme.error)
            when {
                setup == null -> {
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                    Text(t(if (applying) "agent.saving" else "agent.inspecting"), Modifier.semantics {
                        liveRegion = LiveRegionMode.Polite
                    })
                }
                preview.str("error").isNotBlank() -> Text(preview.str("error"), color = MaterialTheme.colorScheme.error)
                token.isBlank() || configs.isEmpty() -> Text(t("agent.error.integration_check_failed"),
                    color = MaterialTheme.colorScheme.error)
                else -> {
                    AgentConnections(configs, token, onReview = { review = it })
                    VAction(t("agent.environment"), selected = showEnvironment) { showEnvironment = !showEnvironment }
                    if (showEnvironment) SelectionContainer {
                        Column {
                            Text("Python ${preview.str("python")} · ${preview.str("tmux")}")
                            Text(tr("agent.helper_observation_storage", preview.str("helper"), preview.str("database")),
                                style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
        }
    }, confirmButton = { BorderedButton(dismiss) { Text(t("common.close")) } },
        dismissButton = { BorderedButton({
            applying = false
            changed = false
            client.configureAgents("inspect")
        }, enabled = setup != null) { Text(t("common.refresh")) } })
}

@Composable internal fun VibeMemory.ProjectAgentConnections() {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        AgentConnections(project = this@ProjectAgentConnections, onReview = ::reviewHooks)
    }
}

internal fun VibeMemory.reviewHooks(review: HookReview) {
    confirm(if (review.install) "agent.save_hooks" else "agent.remove_hooks",
        command("hook", "agent" to review.agent, "install" to review.install, "token" to review.token),
        source(host)?.host?.alias.orEmpty(), hooks = review)
}

private fun connectionHint(config: JsonObject?, info: VibeAgent?): String = when {
    info?.active == true -> t(if (info.agent == "Codex" || info.agent == "Agy") "vibe.turn_ready" else "vibe.ready")
    info?.canInstall == true && !info.installed && info.error == "" -> t("vibe.hook_removed")
    info != null -> info.error.orEmpty()
    config.str("error").isNotEmpty() -> config.str("error")
    !config.flag("supported") -> config.str("support_notice")
    !config.flag("installed") -> ""
    config.str("agent") == "Codex" -> t("agent.codex_trust_hooks")
    else -> t("agent.installed_check_activation")
}

@Composable private fun AgentConnections(
    configs: List<JsonObject> = emptyList(), token: String = "", project: VibeMemory? = null,
    onReview: (HookReview) -> Unit,
) {
    var expanded by remember(project?.host, project?.overview?.project, token) { mutableStateOf<String?>(null) }
    val colors = MaterialTheme.colorScheme
    val state = project?.overview
    val unlocked = project == null || (project.overview.connected && !project.overview.busy && !project.loadingPage)
    for (name in providers) {
        val info = state?.agents?.find { it.agent == name }
        val config = info?.config ?: configs.find { it.str("agent") == name }
        if (state == null && config == null) continue
        val displayName = agentName(name)
        val version = info?.version ?: config.str("version")
        val receipt = info?.token ?: token
        val installed = config.flag("installed") || info?.installed == true
        val waiting = state != null && (name in state.checkingAgents || state.busy && state.busyAgent == name)
        val enabled = unlocked && !waiting
        val blocked = !info?.error.isNullOrEmpty()
        val canSetup = receipt.isNotEmpty() && config.flag("supported")
        val needsSetup = canSetup && (info?.canInstall ?: !installed)
        val open = expanded == name
        val path = info?.path ?: config.str("path")
        val status = when {
            waiting -> t("agent.inspecting")
            info?.selectable == true -> tr("vibe.available", info.models.size)
            blocked -> t("vibe.attention")
            config != null -> config.str("hook_status")
            installed || info?.active == true -> t("agent.hooks_installed")
            else -> t("agent.unchecked")
        }
        fun review(install: Boolean) {
            val checked = config ?: buildJsonObject { put("agent", name); put("path", path) }
            onReview(HookReview(receipt, install, checked, configs))
        }
        Column(Modifier.fillMaxWidth()) {
            val checked = config != null || info?.active == true || installed || !info?.error.isNullOrEmpty()
            Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget),
                horizontalArrangement = Arrangement.spacedBy(8.dp),verticalAlignment = Alignment.CenterVertically) {
                Icon(LauncherIcons.agent(name), null, Modifier.size(20.dp))
                Column(Modifier.weight(1f)) {
                    Text(displayName, Modifier.semantics { heading() }, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                    Text(status,
                        Modifier.semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.labelMedium,
                        color = when {
                            waiting || info?.selectable == true -> colors.primary
                            blocked -> colors.error
                            installed -> colors.primary
                            else -> colors.onSurfaceVariant
                        })
                }
                if (checked) {
                    val label = t(if (open) "common.collapse" else if (installed || info?.active == true ||
                        config.flag("removable")) "agent.manage" else "agent.details")
                    VAction(label, selected = open, modifier = Modifier.semantics { contentDescription = "$displayName · $label" }) {
                        expanded = if (open) null else name
                    }
                }
            }
            if (waiting) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (!waiting && (open || blocked)) {
                connectionHint(config, info).takeIf(String::isNotEmpty)?.let { hint ->
                    Text(hint, Modifier.semantics { liveRegion = LiveRegionMode.Polite }, fontSize = 13.sp, lineHeight = 18.sp,
                        color = if (info?.error.isNullOrEmpty() || needsSetup) colors.onSurfaceVariant else colors.error)
                }
            }
            if (open || project != null && info?.selectable != true && !waiting) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
                    if (needsSetup) VAction(t(if (installed) "vibe.repair" else "vibe.hook"),
                        style = VActionStyle.Primary, enabled = enabled, maxLines = 2) { review(true) }
                    if (project != null) VAction(t("vibe.check"), enabled = enabled, maxLines = 2,
                        modifier = Modifier.semantics {
                            contentDescription = "$displayName · ${t("vibe.check")}"
                            stateDescription = status
                        }) { project.submit(command("probe", "agent" to name)) }
                }
            }
            if (open) {
                if (version.isNotEmpty() && version != t("agent.unknown")) VLabel(version)
                if (path.isNotEmpty()) SelectionContainer { Text(path, style = MaterialTheme.typography.bodySmall) }
                if (project != null) Text(t("vibe.probe_hint"), style = MaterialTheme.typography.bodySmall)
                config?.collection?.let { sc ->
                    agentCollectionKey(sc.flag("supported"), sc.flag("installed"), sc.flag("replaced"))?.let {
                        Text(t(it), style = MaterialTheme.typography.bodySmall)
                    }
                    if (sc.flag("installed") && sc.str("kind") in listOf("mod", "statusline"))
                        Text(t("agent_status.collect.restart"), style = MaterialTheme.typography.bodySmall)
                }
                config.str("capability_labels").takeIf(String::isNotEmpty)?.let {
                    Text(tr("agent.available_event_types", it), style = MaterialTheme.typography.bodySmall)
                }
                if (config.flag("experimental")) Text(t("agent.experimental_unverified"), style = MaterialTheme.typography.bodySmall)
                config.str("limitations").takeIf(String::isNotEmpty)?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
                    if (canSetup && installed && !needsSetup) VAction(t("agent.edit_hooks"), enabled = enabled, maxLines = 2) {
                        review(true)
                    }
                    if (project != null && !info?.installer.isNullOrEmpty()) VAction(t("vibe.update"), enabled = enabled, maxLines = 2) {
                        project.confirm("vibe.update", command("update", "agent" to name), tr("vibe.update_confirm", displayName))
                    }
                    if (receipt.isNotEmpty() && (installed || config.flag("removable")))
                        VAction(t("agent.remove_hooks"), style = VActionStyle.Danger, enabled = enabled) { review(false) }
                }
            }
            if (project != null) HorizontalDivider()
        }
    }
}

@Composable private fun HookChoice(label: String, checked: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
        .toggleable(checked, role = Role.Checkbox, onValueChange = change),
        verticalAlignment = Alignment.CenterVertically) {
        AccentCheckbox(checked, null)
        Text(label, Modifier.padding(start = 4.dp), style = MaterialTheme.typography.labelLarge)
    }
}

@Composable internal fun HookReviewDialog(review: HookReview, host: String, dismiss: () -> Unit, apply: () -> Unit) {
    val install = review.install
    val label = t(if (install) "agent.save_hooks" else "agent.remove_hooks")
    AlertDialog(onDismissRequest = dismiss, title = {
        Text(tr("agent.hooks_named", host), style = MaterialTheme.typography.titleLarge, maxLines = 2,
            overflow = TextOverflow.Ellipsis)
    }, text = {
        Column(Modifier.fillMaxWidth().height(440.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(t(if (install) "agent.install_scope" else "agent.remove_scope"), style = MaterialTheme.typography.bodyMedium)
            review.configs.forEachIndexed { index, config ->
                val name = config.str("agent")
                val selected = name in review.targets
                if (index == 1) Text(t("agent.also_apply"), style = MaterialTheme.typography.labelLarge)
                VGroup {
                    if (index == 0) Text(agentName(name), fontWeight = FontWeight.SemiBold)
                    else HookChoice(agentName(name), selected) { review.select(name, it) }
                    if (selected) HookChanges(config, name, review)
                }
            }
        }
    }, confirmButton = {
        VAction(label, style = if (install) VActionStyle.Primary else VActionStyle.Danger, click = apply)
    }, dismissButton = { BorderedButton(dismiss) { Text(t("common.cancel")) } })
}

@Composable private fun HookChanges(config: JsonObject, name: String, review: HookReview) {
    val small = MaterialTheme.typography.bodySmall
    val sc = config.collection
    Text(t("agent.config_file"), style = MaterialTheme.typography.labelMedium)
    SelectionContainer { Text(config.str("path"), style = small) }
    if (config.flag("experimental")) Text(t("agent.experimental_unverified"), style = small)
    if (!review.install) {
        if (sc.flag("installed")) Text(config.str("detail_notice"), style = small)
        return
    }
    if (sc.flag("supported")) {
        val label = when (name) {
            "Claude" -> "agent_status.collect_plugin"
            "Agy" -> "agent_status.collect_line"
            else -> "agent_status.collect_limit"
        }
        HookChoice(t(label), name in review.detailed) { review.collect(name, it) }
        Text(config.str("detail_notice"), style = small)
        if (sc.flag("installed") && name !in review.detailed) Text(t("agent_status.collect_description"), style = small)
        if (sc.flag("replaced")) Text(t("agent_status.collect.replaced"), style = small, color = MaterialTheme.colorScheme.error)
    } else if (config.flag("supported")) Text(t("agent_status.collect_unavailable"), style = small)
    if (name == "Codex") Text(t("agent.codex_trust_hooks"), style = small)
    (config["events"] as? JsonArray)?.takeIf { it.isNotEmpty() }?.let { events ->
        var open by remember(review, name) { mutableStateOf(false) }
        TextButton(onClick = { open = !open }) {
            Text((if (open) "▾ " else "▸ ") + tr("agent.added_hooks", events.size))
        }
        if (open) Text(events.joinToString { it.jsonPrimitive.content }, style = small)
    }
}
