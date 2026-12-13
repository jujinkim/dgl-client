package kim.jujin.dglc.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kotlinx.serialization.json.*

@Composable internal fun AgentBadge(state: PanelAgentState, onDetails: (() -> Unit)? = null) {
    val agent = state.agent ?: return
    val modifier = if (onDetails == null) Modifier else Modifier.widthIn(min = 48.dp).height(48.dp)
        .clickable(role = Role.Button, onClick = onDetails)
        .semantics { contentDescription = tr("agent.window_status", state.label) }.padding(horizontal = 4.dp)
    Row(modifier, verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp, androidx.compose.ui.Alignment.CenterHorizontally)) {
        Icon(LauncherIcons.agent(agent), null, Modifier.size(16.dp))
        if (state.kind != null) UiGlyph(agentIcon(state.kind))
        if (onDetails == null) Text(state.label, style = MaterialTheme.typography.labelSmall, maxLines = 2,
            overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        else if (state.unread.isNotEmpty()) Text(state.unread.size.toString(), Modifier.clearAndSetSemantics {},
            style = MaterialTheme.typography.labelSmall, maxLines = 1)
    }
}

@Composable internal fun AgentDetails(client: ClientConnection, model: AppModel, pane: String? = null, dismiss: () -> Unit) {
    var showHooks by remember(client, pane) { mutableStateOf(false) }
    if (showHooks) {
        AgentHookSettings(client, dismiss)
        return
    }
    val snapshot by client.agents.collectAsState()
    val notices by model.agentNotifications.collectAsState()
    AlertDialog(onDismissRequest = dismiss, title = { Text(tr("agent.integration_named", client.host.alias)) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val now = System.currentTimeMillis()
            val panel = snapshot.panelState(pane, client.agentEndpoint, notices, now)
            if (panel.observations.isNotEmpty()) Text(t("agent.last_observed_note"))
            AgentBadge(panel)
            val remote by client.remote.collectAsState()
            panel.observations.forEach { o ->
                val phase = agentPhaseLabel(snapshot.phaseOf(o, now))
                Text(listOfNotNull(agentName(o.agent), phase, remote.targetLabel(o.session, o.pane)).joinToString(" · ") +
                    if (o.actor != "parent") t("agent.subagent_suffix") else "")
                o.last?.takeIf { snapshot.current(now) }?.let {
                    Row { UiGlyph(agentIcon(it.kind)); Text("${agentMessage(it.kind)} · ${it.event}\n${java.util.Date(it.at)}") }
                    if (o.supported.isNotEmpty())
                        Text(tr("agent.observed_event_types", o.supported.joinToString { agentMessage(it) }), style = MaterialTheme.typography.labelSmall)
                }
                Text(tr("agent.diagnostics_ids", o.session, o.window, o.pane), style = MaterialTheme.typography.labelSmall)
                BorderedButton({
                    model.openAgentObservation(client, o)
                    dismiss()
                }) { Text(t("agent.go_pane")) }
            }
            if (pane == null) {
                Text(t("agent.basic_observation"))
                BorderedButton({
                    client.configureAgents("inspect")
                    showHooks = true
                }) { Text(t("agent.advanced_hooks")) }
            }
        }
    }, confirmButton = { BorderedButton(dismiss) { Text(t("common.close")) } })
}

@Composable private fun AgentHookSettings(client: ClientConnection, dismiss: () -> Unit) {
    val setup by client.agentSetup.collectAsState()
    val preview = setup?.let { runCatching { Json.parseToJsonElement(it).jsonObject }.getOrNull() }
    val token = preview?.get("token")?.jsonPrimitive?.content
    val configs = preview?.get("configs")?.jsonArray.orEmpty().map { it.jsonObject }
    fun flag(o: JsonObject, name: String) = o[name]?.jsonPrimitive?.booleanOrNull == true
    var changes by remember(client, token) { mutableStateOf(emptySet<String>()) }
    fun removable(c: JsonObject): Boolean {
        val detail = c["status_collection"]?.jsonObject
        return flag(c, "installed") || (detail != null && (flag(detail, "installed") || flag(detail, "replaced")))
    }
    val targets = configs.filter { it["agent"]?.jsonPrimitive?.content in changes }
    var selected by remember(client, token) {
        mutableStateOf(configs.filter { it["status_collection"]?.jsonObject?.let { sc -> flag(sc, "installed") } == true }
            .mapNotNull { it["agent"]?.jsonPrimitive?.content }.toSet())
    }
    AlertDialog(onDismissRequest = dismiss, title = { Text(tr("agent.hooks_named", client.host.alias)) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(t("agent.optional_setup_existing_kept"))
            BorderedButton({ changes = emptySet(); client.configureAgents("inspect") }) { Text(t("agent.inspect_before_install")) }
            if (preview == null) Text(t("agent.inspecting"))
            preview?.get("error")?.jsonPrimitive?.content?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (token != null) {
                Text("Python ${preview["python"]?.jsonPrimitive?.content} · ${preview["tmux"]?.jsonPrimitive?.content}")
                Text(tr("agent.helper_observation_storage", preview["helper"]?.jsonPrimitive?.content, preview["database"]?.jsonPrimitive?.content))
                configs.forEach { c ->
                    Text("${c["agent"]?.jsonPrimitive?.content}: ${c["version"]?.jsonPrimitive?.content}\n${c["path"]?.jsonPrimitive?.content}")
                    Text(if (c["installed"]?.jsonPrimitive?.boolean == true) t("agent.installed_check_activation_detail") else t("agent.not_installed"))
                    Text(if (c["supported"]?.jsonPrimitive?.boolean == true) tr("agent.added_hooks", c["events"]?.jsonArray?.joinToString { it.jsonPrimitive.content }) else c["support_notice"]?.jsonPrimitive?.content.orEmpty())
                    if (c["experimental"]?.jsonPrimitive?.boolean == true) Text(t("agent.experimental_unverified"))
                    c["error"]?.jsonPrimitive?.content?.takeIf { it.isNotEmpty() }?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    Text(tr("agent.available_event_types", c["capabilities"]?.jsonArray?.joinToString { it.jsonPrimitive.content }))
                    c["limitations"]?.jsonPrimitive?.content?.takeIf { it.isNotEmpty() }?.let { Text(it) }
                    val agent = c["agent"]?.jsonPrimitive?.content
                    if (agent != null && (flag(c, "supported") || removable(c))) {
                        c["detail_notice"]?.jsonPrimitive?.content?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                        AgentHookChoice(agent, "agent.changes.allow", agent in changes) {
                            changes = if (it) changes + agent else changes - agent
                        }
                    }
                    c["status_collection"]?.let { runCatching { it.jsonObject }.getOrNull() }?.let { sc ->
                        agentCollectionKey(flag(sc, "supported"), flag(sc, "installed"), flag(sc, "replaced"))?.let {
                            Text(t(it), color = if (flag(sc, "replaced")) MaterialTheme.colorScheme.error else androidx.compose.ui.graphics.Color.Unspecified)
                        }
                        if (agent != null && agent in changes && flag(c, "supported") && flag(sc, "supported")) {
                            AgentHookChoice(agent, "agent_status.collect", agent in selected) {
                                selected = if (it) selected + agent else selected - agent
                            }
                        }
                    }
                }
                Text(t("agent.codex_trust_hooks"))
                Text(t("agent_status.collect_description"), style = MaterialTheme.typography.bodySmall)
                Text(t("agent_status.collect.restart"), style = MaterialTheme.typography.bodySmall)
                BorderedButton({
                    client.configureAgents("install", token, selected intersect changes, changes)
                    changes = emptySet()
                }, enabled = targets.isNotEmpty() && targets.all { flag(it, "supported") }) { Text(t("agent.install_integration")) }
                BorderedButton({
                    client.configureAgents("remove", token, changeAgents = changes)
                    changes = emptySet()
                }, enabled = targets.any(::removable)) { Text(t("agent.remove_dagali_hooks_only")) }
            }
        }
    }, confirmButton = { BorderedButton(dismiss) { Text(t("common.close")) } })
}

@Composable private fun AgentHookChoice(agent: String, label: String, checked: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(checked, role = Role.Checkbox, onValueChange = change),
        verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
        AccentCheckbox(checked, null)
        Text("${agentName(agent)} · ${t(label)}", Modifier.padding(start = 4.dp))
    }
}

@Composable internal fun AgentNotifications(model: AppModel, dismiss: () -> Unit) {
    val notices by model.agentNotifications.collectAsState()
    AlertDialog(onDismissRequest = dismiss, title = { Text(tr("agent.recent_notifications_unread", notices.count { !it.read })) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(t("agent.recent_limit_note"))
            if (notices.isEmpty()) Text(t("agent.no_notifications_received"))
            notices.forEach { n ->
                Row {
                    if (!n.read) Icon(UiIcons.unread, t("common.unread"), Modifier.size(20.dp))
                    Text(tr("agent.notice_with_diagnostics", agentName(n.event.agent), n.endpoint, n.event.session, n.event.window, n.event.pane) + if (n.event.actor != "parent") t("agent.subagent_suffix") else "")
                }
                Row { UiGlyph(agentIcon(n.event.kind)); Text(agentMessage(n.event.kind)) }
                Text(n.event.event, style = MaterialTheme.typography.labelSmall)
                NotificationTime(n.event.at)
                BorderedButton({ model.openAgentNotice(n.id); dismiss() }) { Text(t("agent.go_pane_mark_read")) }
            }
        }
    }, confirmButton = { BorderedButton(dismiss) { Text(t("common.close")) } })
}

@Composable internal fun AgentNotificationSettingsUi(model: AppModel) {
    val local by model.local.collectAsState()
    val settings = local.preferences.agentNotifications
    SettingsGroup(t("agent.notifications"), t("settings.notifications_description")) {
        listOf(t("agent.questions_approval_requests") to settings.questions, t("agent.response_end_signals") to settings.responses,
            t("agent.explicit_errors") to settings.errors, t("agent.os_notifications") to settings.os).forEachIndexed { i, (label, enabled) ->
            // OS notification permission and delivery stay on this device.
            SettingsCheckRow(label, enabled, synced = i < 3) { value ->
                val next = when (i) { 0 -> settings.copy(questions = value); 1 -> settings.copy(responses = value); 2 -> settings.copy(errors = value); else -> settings.copy(os = value) }
                model.modify { it.copy(preferences = it.preferences.copy(agentNotifications = next)) }
            }
        }
        SettingsNote(t("agent.in_app_notifications_note_running"), Modifier.padding(bottom = 6.dp))
    }
}
