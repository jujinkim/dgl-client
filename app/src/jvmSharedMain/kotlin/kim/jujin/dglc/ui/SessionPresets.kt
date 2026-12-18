package kim.jujin.dglc.ui

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*

@Composable internal fun PresetStar() {
    Icon(UiIcons.star, contentDescription = null, modifier = Modifier.size(14.dp),
        tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f))
}

@Composable internal fun PresetProgress() {
    Text(t("presets.connecting"), color = MaterialTheme.colorScheme.primary,
        style = MaterialTheme.typography.labelMedium, maxLines = 1)
}

@Composable internal fun PresetRows(model: AppModel, host: HostProfile, source: ClientConnection?, remote: RemoteState,
    presets: Map<String, String>, enabled: Boolean = true) {
    val opening by model.openingPresets.collectAsState()
    val live = remote.sessions.mapTo(mutableSetOf()) { it.name }
    for (name in presets.keys.sorted().filterNot(live::contains)) key(host.id, name) {
        val pending = opening[host.id] == name
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            TextButton({ model.openPreset(host, name, source) }, enabled = enabled && !pending, modifier = Modifier.weight(1f)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    PresetStar()
                    Text(name, Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (pending) PresetProgress()
                }
            }
            TreeMenu(tr("common.menu_for", name), listOf(t("presets.remove") to { model.removePreset(host.id, name) }))
        }
    }
}

@Composable internal fun PresetDialog(model: AppModel, host: String, original: String?, initialName: String,
    initialFolder: String, client: ClientConnection? = null, session: String? = null, dismiss: () -> Unit) {
    var name by remember { mutableStateOf(initialName) }
    var directory by remember { mutableStateOf(initialFolder) }
    var editedDirectory by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val owner = remember { Any() }
    WorkspaceInputBlock(model, owner, true)
    DisposableEffect(model) { model.presetEditing = true; onDispose { model.presetEditing = false } }
    LaunchedEffect(client, session) {
        if (client != null && session != null) {
            val generation = client.generation
            val suggestion = runCatching { client.presetDirectory(session, generation) }.getOrNull()
            if (suggestion != null && client.generation == generation && !editedDirectory) directory = suggestion
        }
    }
    AlertDialog(onDismissRequest = dismiss, title = { Text(t(if (original == null) "presets.register" else "presets.edit")) },
        text = { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(name, { name = it; error = null }, singleLine = true, label = { Text(t("common.name")) })
            OutlinedTextField(directory, { editedDirectory = true; directory = it; error = null }, singleLine = true,
                label = { Text(t("presets.folder")) }, placeholder = { Text(t("presets.folder_hint")) })
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        } },
        confirmButton = { TextButton({
            runCatching { model.savePreset(host, original, name, directory) }
                .onSuccess { dismiss() }.onFailure { error = it.message ?: t("presets.invalid") }
        }) { Text(t("common.save")) } },
        dismissButton = { TextButton(dismiss) { Text(t("common.cancel")) } })
}

@Composable internal fun PresetSettings(model: AppModel, local: LocalState) {
    var selected by remember { mutableStateOf(model.selected.value?.host?.id) }
    val host = local.hosts.firstOrNull { it.id == selected } ?: local.hosts.firstOrNull()
    if (host == null) { Text(t("host.empty_state")); return }
    var editing by remember(host.id) { mutableStateOf(false) }
    var original by remember(host.id) { mutableStateOf<String?>(null) }
    val presets = local.sessionPresets[host.id].orEmpty()
    SettingsGroup(t("common.host")) {
        SettingsChoiceRow(null, local.hosts.map { it.id to it.alias }, host.id) { selected = it }
    }
    SettingsGroup(host.alias, synced = true) {
        if (presets.isEmpty()) Text(t("presets.empty"), Modifier.padding(12.dp))
        for ((name, path) in presets.toSortedMap()) key(name) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { SettingsNavRow(name, { original = name; editing = true }, value = path) }
                TreeMenu(tr("common.menu_for", name), listOf(t("presets.remove") to { model.removePreset(host.id, name) }))
            }
        }
        TextButton({ original = null; editing = true }) { Text(t("presets.register")) }
    }
    if (editing) PresetDialog(model, host.id, original, original.orEmpty(), presets[original].orEmpty()) { editing = false }
}
