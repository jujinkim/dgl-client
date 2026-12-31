package kim.jujin.dglc.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import kim.jujin.dglc.AppModel
import kim.jujin.dglc.ClientConnection
import kim.jujin.dglc.core.*

private val manager = Regex("dgl-vibe-[a-f0-9]{32}")
internal fun isVibeManager(name: String) = manager.matches(name)

internal class SessionImport(val client: ClientConnection, target: RemoteSession? = null) {
    val generation = client.generation
    var target by mutableStateOf(target)
        private set
    var preview by mutableStateOf<String?>(null)
    var submitted by mutableStateOf<Pair<String, String>?>(null)

    fun choose(session: RemoteSession?) {
        if (submitted != null) return
        target = session
        preview = null
    }

    fun current(view: VibeMemory) = view.prompt?.sessions === this && view.projectHost == client.host.id &&
        view.source(view.projectHost) === client && generation == client.generation
}

internal fun AppModel.openVibeSession(client: ClientConnection, generation: Long, session: String, name: String) {
    val target = client.remote.value.sessions.find { it.id == session && it.name == name }
    val id = client.host.id
    val status = client.status.value
    if (target == null || isVibeManager(name) || client.generation != generation || status.checking ||
        status.phase !in setOf(Phase.Ready, Phase.Selecting, Phase.MissingSession) ||
        (client !in connections.value && hostProbes.value[id]?.takeIf { it.live }?.client !== client)) {
        client.notice.value = t("vibe.session_error")
        return
    }
    modify { it.copy(preferences = it.preferences.copy(vibeMode = true)) }
    vibe.go(VibeScreen.Home)
    vibe.bind(client)
    vibe.go(VibeScreen.Projects)
    vibe.host = id
    vibe.prompt = VibePrompt(t("vibe.import_session"), "", client.host.alias, {}, sessions = SessionImport(client, target))
    vibe.refresh++
}

internal fun VibeMemory.pickSession(picker: ProjectFolders) {
    if (picker.current(this) && response.composition == null) {
        prompt = prompt?.copy(sessions = SessionImport(picker.client))
    }
}

// Use the host's existing connection throughout. Polls can advance the version, but a new
// connection or a different generation must never receive the previous import.
internal fun VibeMemory.advanceSessionImport(model: AppModel) {
    val dialog = prompt?.sessions ?: return
    if (!dialog.current(this) || (dialog.preview != null && !projectState.connected)) {
        prompt = null
        warning = projectState.error.ifEmpty { t("vibe.session_error") }
        return
    }
    val target = dialog.target ?: return
    val state = projectState
    if (state.busy || pending != null) return
    val submitted = dialog.submitted
    if (submitted != null) {
        prompt = null
        val matched = state.connected && !dialog.client.status.value.checking &&
            state.ack == submitted.first && state.projects.find { it.id == state.project }?.path == submitted.second &&
            dialog.client.remote.value.sessions.any { it.id == target.id && it.name == target.name }
        val tab = if (matched) model.openSession(dialog.client, target.id, expectedGeneration = dialog.generation) else null
        if (tab != null) {
            host = dialog.client.host.id
            attachTerminal(scope, tab)
            go(VibeScreen.Terminal)
        } else warning = state.error.ifEmpty { t("vibe.session_error") }
    } else if (dialog.preview == null && state.connected && state.installed) {
        val q = command("sessionFolder", "session" to target.id, "name" to target.name)
        dialog.preview = runCatching { dialog.client.vibeRequest(state.version, q.toString()) }.getOrNull().orEmpty()
    }
}

internal fun VibeMemory.importSession(dialog: SessionImport, page: VibeFolders, path: String) {
    val tmux = page.tmux ?: return
    if (!dialog.current(this) || dialog.submitted != null || dialog.preview != page.id || page != projectState.folders ||
        page.loading || page.failed || tmux.session != dialog.target?.id || tmux.name != dialog.target?.name ||
        path.isEmpty() || (path != tmux.root && path != page.path)) return
    val q = command("importSession", "preview" to page.id, "path" to path, "confirmed" to true)
    projectRequest(q)?.let { dialog.submitted = it to path }
}

@Composable internal fun VibeMemory.SessionImportDialog(model: AppModel, dialog: SessionImport) {
    val remote by dialog.client.remote.collectAsState()
    val state = projectState
    val target = dialog.target
    val page = state.folders?.takeIf { it.id == dialog.preview && !it.loading }
    val cancel = {
        if (dialog.submitted == null) {
            if (prompt?.folders != null) prompt = prompt?.copy(sessions = null)
            else {
                prompt = null
                model.modify { it.copy(preferences = it.preferences.copy(vibeMode = false)) }
            }
        }
    }
    AlertDialog(onDismissRequest = cancel,
        title = { Text(t("vibe.import_session") + " · " + dialog.client.host.alias) },
        text = {
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 400.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (target != null) item { Text("${target.name} · ${target.id}", style = MaterialTheme.typography.titleMedium) }
                when {
                    !state.connected || state.busy -> item { Text(state.error.ifEmpty { t("files.loading") }) }
                    !state.installed -> item {
                        Text(if (state.runnerAction == null || state.runner?.installedNewer == true) state.runnerNotice else state.runnerConsent)
                        if (state.error.isNotEmpty() && state.error != state.runnerNotice)
                            Text(state.error, color = MaterialTheme.colorScheme.error)
                    }
                    target == null -> {
                        val sessions = remote.sessions.filterNot { isVibeManager(it.name) }
                        if (sessions.isEmpty()) item { Text(t("vibe.session_empty")) }
                        items(sessions, key = { it.id }) { session ->
                            Text("${session.name} · ${session.id}", Modifier.fillMaxWidth().heightIn(min = 48.dp)
                                .clickable(role = Role.Button) { dialog.choose(session) }.padding(vertical = 12.dp))
                        }
                    }
                    dialog.preview == "" || page?.failed == true -> item {
                        Text(t("vibe.session_error"), color = MaterialTheme.colorScheme.error)
                    }
                    page?.tmux == null -> item { Text(t("files.loading")) }
                    else -> {
                        item { Text(t("vibe.session_note")) }
                        val paths = listOf(page.tmux.root to "vibe.session_root", page.path to "vibe.session_cwd")
                        for ((path, label) in paths.distinctBy { it.first }.filter { it.first.isNotEmpty() }) item {
                            val existing = state.projects.find { it.path == path }
                            Column(Modifier.fillMaxWidth().clickable(role = Role.Button) {
                                importSession(dialog, page, path)
                            }.padding(vertical = 8.dp)) {
                                Text(t(label), style = MaterialTheme.typography.titleSmall)
                                Text(path)
                                Text(if (existing == null) t("vibe.session_new") else t("vibe.session_existing") + " · " + existing.name,
                                    color = MaterialTheme.colorScheme.primary)
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            // This button installs at once. A downgrade is rare and needs the setup screen's prompt.
            val action = state.runnerAction.takeIf { state.runner?.installedNewer != true }
            if (action != null) {
                BorderedButton({ if (dialog.current(this)) projectRequest(command("install", "confirmed" to true), state.version) }) {
                    Text(action)
                }
            } else if (target != null && dialog.submitted == null) {
                BorderedButton({ dialog.choose(null) }) { Text(t("vibe.back")) }
            }
        },
        dismissButton = {
            if (dialog.submitted == null) BorderedButton(cancel) { Text(t("common.cancel")) }
        })
}
