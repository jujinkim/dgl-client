package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import kim.jujin.dglc.ClientConnection
import kim.jujin.dglc.core.t

// Browsing changes the snapshot version, but the form must stay with its original connection.
internal class ProjectFolders(val client: ClientConnection) {
    private val generation = client.generation
    var request by mutableStateOf<String?>(null)

    fun current(view: VibeMemory) = view.prompt?.folders === this && view.projectHost == client.host.id &&
        view.source(view.projectHost) === client && client.generation == generation &&
        view.projectState.connected && view.projectState.installed && (view.host != view.projectHost || view.pending == null)
}

internal fun VibeMemory.registerProject() {
    if (popup != VibeScreen.Projects) go(VibeScreen.Projects)
    val client = source(projectHost) ?: return
    val picker = ProjectFolders(client)
    response = TextFieldValue()
    prompt = VibePrompt(t("vibe.register"), t("vibe.path"), client.host.alias, { path ->
        if (!picker.current(this) || picker.request != null) {
            warning = t("vibe.stale")
        } else if (projectRequest(command("register", "text" to path, "confirmed" to true)) != null) {
            prompt = null
        }
    }, picker)
}

internal fun VibeMemory.browseFolders(picker: ProjectFolders, path: String = "", page: Long = 0) {
    if (!picker.current(this) || response.composition != null) return
    // This read has its own receipt. Never send the editable path or mark a mutation busy.
    val query = command("folders", "path" to path, "page" to page)
    picker.request = runCatching { picker.client.vibeRequest(projectState.version, query.toString()) }
        .getOrNull().orEmpty()
}

internal fun VibeMemory.useFolder(picker: ProjectFolders, listing: VibeFolders) {
    if (!picker.current(this) || picker.request != listing.id || projectState.folders != listing ||
        listing.loading || listing.failed || listing.path.isEmpty()) return
    response = TextFieldValue(listing.path, TextRange(listing.path.length))
    picker.request = null
}

@Composable internal fun VibeMemory.ProjectFolderDialog(picker: ProjectFolders) {
    val id = picker.request ?: return
    val listing = projectState.folders?.takeIf { it.id == id && !it.loading }
    val cancel = { picker.request = null }
    Dialog(onDismissRequest = cancel) {
        Surface(shape = MaterialTheme.shapes.extraLarge, color = MaterialTheme.colorScheme.surfaceContainerHigh) {
            Column(Modifier.fillMaxWidth().heightIn(max = 480.dp).padding(12.dp)) {
                Text(t("vibe.pick_folder") + " · " + picker.client.host.alias, style = MaterialTheme.typography.titleMedium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (listing != null || id.isEmpty()) {
                    VStrip {
                        VAction(t("vibe.folder_home")) { browseFolders(picker) }
                        if (listing != null && listing.parent.isNotEmpty()) {
                            VAction(t("files.up")) { browseFolders(picker, listing.parent) }
                        }
                        if (listing?.failed == true) {
                            VAction(t("vibe.refresh")) { browseFolders(picker, listing.path, listing.page) }
                        } else if (listing != null) {
                            if (listing.page > 0) VAction(t("vibe.folder_prev")) {
                                browseFolders(picker, listing.path, listing.page - 1)
                            }
                            if (listing.more) VAction(t("vibe.folder_next")) {
                                browseFolders(picker, listing.path, listing.page + 1)
                            }
                        }
                    }
                    if (listing != null) Text(listing.path, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodySmall,
                        maxLines = 1, overflow = TextOverflow.StartEllipsis)
                }
                HorizontalDivider()
                key(id) {
                    LazyColumn(Modifier.fillMaxWidth().weight(1f)) {
                        when {
                            id.isEmpty() -> item { Text(t("vibe.stale"), Modifier.padding(8.dp)) }
                            listing == null -> item { Text(t("files.loading"), Modifier.padding(8.dp)) }
                            listing.failed -> item { Text(t("vibe.path_error"), Modifier.padding(8.dp), color = MaterialTheme.colorScheme.error) }
                            listing.entries.isEmpty() -> item { Text(t("vibe.folder_empty"), Modifier.padding(8.dp)) }
                            else -> items(listing.entries) { entry ->
                                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) {
                                    browseFolders(picker, entry.path)
                                }.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Text(entry.name, Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    Text("›")
                                }
                            }
                        }
                    }
                }
                HorizontalDivider()
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                    BorderedButton(cancel) { Text(t("common.cancel")) }
                    if (listing != null && !listing.failed) {
                        BorderedButton({ useFolder(picker, listing) }) { Text(t("vibe.use_folder")) }
                    }
                }
            }
        }
    }
}
