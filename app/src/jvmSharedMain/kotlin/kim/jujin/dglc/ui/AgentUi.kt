package kim.jujin.dglc.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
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

@Composable internal fun AgentNotifications(model: AppModel, dismiss: () -> Unit) {
    val notices by model.agentNotifications.collectAsState()
    val local by model.local.collectAsState()
    AlertDialog(onDismissRequest = dismiss, title = { Text(tr("agent.recent_notifications_unread", notices.count { !it.read })) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(t("agent.recent_limit_note"))
            if (notices.isEmpty()) Text(t("agent.no_notifications_received"))
            notices.forEach { n ->
                Row {
                    if (!n.read) Icon(UiIcons.unread, t("common.unread"), Modifier.size(20.dp))
                    val place = n.chatPlace(local.hosts)
                    Text(if (place != null) "${agentName(n.event.agent)} · $place · ${displayTreeText(n.chat?.name.orEmpty())}"
                        else tr("agent.notice_with_diagnostics", agentName(n.event.agent), n.endpoint, n.event.session, n.event.window, n.event.pane) + if (n.event.actor != "parent") t("agent.subagent_suffix") else "")
                }
                Row { UiGlyph(agentIcon(n.event.kind)); Text(agentMessage(n.event.kind)) }
                if (n.chat == null) Text(n.event.event, style = MaterialTheme.typography.labelSmall)
                NotificationTime(n.event.at)
                BorderedButton({ model.openAgentNotice(n.id); dismiss() }) { Text(t(if (n.chat == null) "agent.go_pane_mark_read" else "agent.open_chat")) }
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
