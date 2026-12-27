package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.WorkspaceRepository
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonPrimitive

internal data class VibeTab(val screen: VibeScreen, val host: String, val project: String, val conversation: String?) {
    val scope get() = "$host:$project"
    val key get() = "$scope:$conversation"
    fun matches(s: VibeHostOverview) = project == s.project && conversation == s.conversation
    fun selection() = command("snapshot", "project" to project, "conversation" to conversation.orEmpty(),
        "latest" to (conversation == null))
    private val kind get() = when (screen) {
        Code -> Files
        Diff -> Changes
        else -> screen
    }
    fun samePage(other: VibeTab) = kind == other.kind &&
        (kind == Home || host == other.host && project == other.project && conversation == other.conversation)
}

/** No runtime pages, host identities, buffers or command receipts are serialized. */
internal class VibeTabs(private val geometry: WorkspaceRepository? = null) {
    var workspace by mutableStateOf(geometry?.read() ?: WorkspaceState())
        private set
    private val pages = mutableStateMapOf<String, VibeTab>()
    private var next = 0L
    var wide by mutableStateOf(false)
        private set
    val multiple get() = wide && workspace.groups.size > 1
    val selected get() = pages[workspace.activeTab]
    private var visible by mutableStateOf(emptySet<String>())
    val background get() = if (!multiple) emptyList() else visible.mapNotNull { id ->
        if (id == workspace.activeGroup) null else pages[workspace.groups[id]?.selected]?.takeIf { it.screen != Home }
    }
    private val snapshots = mutableStateMapOf<String, VibeHostOverview>()
    fun page(id: String?) = pages[id]

    fun resize(wide: Boolean, view: VibeMemory) {
        if (this.wide == wide) return
        this.wide = wide
        if (!wide) showing(emptySet())
        else if (view.screen != Home || !multiple || selected != null || pages.isEmpty()) show(view)
    }

    fun showing(groups: Set<String>) {
        visible = groups
        val keep = background.map { it.key }.toSet()
        snapshots.keys.toList().filterNot { it in keep }.forEach { snapshots.remove(it) }
    }

    fun show(view: VibeMemory) {
        if (!wide || view.screen !in listOf(Home, Chat, Tasks, Files, Code, Changes, Diff, Logs)) return
        val q = view.pending
        val page = if (q != null) VibeTab(view.screen, view.host, q.str("project"),
            if (q["latest"] == JsonPrimitive(true)) null else q.str("conversation"))
        else VibeTab(view.screen, view.host, view.overview.project, view.overview.conversation)
        val tab = pages.entries.find { it.value.samePage(page) }?.key ?: (++next).toString()
        pages[tab] = page
        workspace = workspace.add(tab)
    }

    // Resolve a project shortcut or the first send in place. If the resulting
    // conversation is already open, return to its group instead of duplicating it.
    fun resolved(host: String, state: VibeHostOverview) {
        if (!wide) return
        val id = workspace.activeTab ?: return
        val page = pages[id] ?: return
        if (page.screen == Home || page.host != host || page.matches(state)) return
        val updated = page.copy(project = state.project, conversation = state.conversation)
        val existing = pages.entries.find { it.key != id && it.value.samePage(updated) }?.key
        if (existing == null) pages[id] = updated else {
            pages.remove(id)
            workspace = workspace.close(id).select(existing)
            pages[existing] = updated
        }
    }

    fun closeFiles(scope: String) {
        for ((id, page) in pages.toMap()) {
            if (page.scope != scope || page.screen != Code) continue
            workspace = workspace.close(id)
            pages.remove(id)
        }
    }

    fun sent(key: String, conversation: String) {
        for ((id, page) in pages.toMap()) {
            if (page.screen != Home && page.key == key && page.conversation == "")
                pages[id] = page.copy(conversation = conversation)
        }
    }

    fun change(view: VibeMemory, transform: (WorkspaceState) -> WorkspaceState) {
        val before = workspace
        val after = transform(before)
        if (before == after) return
        workspace = after
        pages.keys.toList().filter { after.groupOf(it) == null }.forEach { pages.remove(it) }
        if (before.activeTab != after.activeTab || before.activeGroup != after.activeGroup && after.activeTab == null)
            view.activatePage(selected)
        if (before.root != after.root) runCatching { geometry?.save(after.root) }.onFailure {
            view.warning = t("app.workspace_layout_save_failed")
        }
    }

    fun remember(host: String, old: VibeHostOverview) {
        val page = background.find { it.host == host && it.matches(old) } ?: return
        snapshots[page.key] = old
    }

    fun snapshot(page: VibeTab, state: VibeHostOverview, summary: Boolean = false): VibeHostOverview? {
        val live = state.takeIf { page.matches(it) }
        return if (summary) snapshots[page.key] ?: live else live ?: snapshots[page.key]
    }

    suspend fun refresh(view: VibeMemory, client: ClientConnection) {
        val host = client.host.id
        val state = view.hosts[host] ?: return
        for (page in background.distinctBy { it.key }) {
            if (page.host != host || (!view.onHome && page.matches(state)) || page.conversation.isNullOrEmpty() ||
                page.screen !in listOf(Chat, Tasks, Logs)) continue
            val after = snapshots[page.key]?.version ?: 0
            val result = withContext(Dispatchers.Default) {
                runCatching { client.vibePreview(page.project, page.conversation, after)
                    ?.let { vibeJson.decodeFromString<VibeHostOverview>(it) } }.getOrNull()
            } ?: continue
            if (view.source(host) === client && page in background && page.matches(result)) snapshots[page.key] = result
        }
    }
}

private fun VibeMemory.tabTitle(page: VibeTab): String {
    if (page.screen == Home) return t("vibe.home")
    val state = hosts[page.host]
    val name = when (page.screen) {
        Chat -> when (page.conversation) {
            null -> t("vibe.chat")
            "" -> t("vibe.new")
            else -> state?.conversations?.find { state.project == page.project && it.id == page.conversation }?.name
                ?: state?.summaries?.find { it.project == page.project && it.conversation == page.conversation }?.name
                ?: page.conversation
        }
        Tasks -> t("vibe.tasks")
        Files, Code -> t("vibe.files")
        Changes, Diff -> t("vibe.changes")
        Logs -> t("vibe.logs")
        else -> t("vibe.project")
    }
    val project = state?.projects?.find { it.id == page.project }?.name ?: page.project
    return "$name · $project · ${clients[page.host]?.host?.alias ?: page.host}"
}

@Composable internal fun ColumnScope.VibeGroups(view: VibeMemory, content: @Composable ColumnScope.() -> Unit) {
    val tabs = view.tabs
    val workspace = tabs.workspace
    val focus = LocalFocusManager.current
    fun change(transform: (WorkspaceState) -> WorkspaceState) {
        focus.clearFocus()
        tabs.change(view, transform)
    }
    DisposableEffect(tabs) { onDispose { tabs.showing(emptySet()) } }
    WorkspaceGroups(workspace, ::change, "workspace.group", visibleGroups = { ids ->
        SideEffect { tabs.showing(ids) }
    }, underlineTabs = true, tabLabel = { tab -> tabs.page(tab)?.let { view.tabTitle(it) } },
        tabContent = { tab, label, chosen ->
            TextButton({ change { it.select(tab) } }, Modifier.widthIn(max = 208.dp).height(48.dp)
                .semantics { selected = chosen }, contentPadding = PaddingValues(horizontal = 8.dp)) {
                Text(label, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }, tabActions = { tab -> listOf(t("workspace.close_tab") to { change { it.close(tab) } }) }
    ) { id, group, _ ->
        val current = workspace.activeGroup == id
        val page = tabs.page(group.selected)
        if (current && (page != null || !tabs.multiple || view.screen != Home)) {
            Column(Modifier.fillMaxSize()) { content() }
        } else {
            val activate = { change { it.activate(id) } }
            if (page == null) {
                Column(Modifier.fillMaxSize().clickable(onClick = activate).verticalScroll(rememberScrollState()).padding(12.dp),
                    horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
                    Text(t("vibe.empty_group"), fontSize = 14.sp)
                    VAction(t("vibe.projects")) { activate(); view.go(Projects) }
                    if (view.project != null) {
                        VAction(t("vibe.new")) {
                            activate()
                            view.openProject(view.host, view.overview.project, "")
                        }
                        VAction(t("vibe.tasks")) { activate(); view.go(Tasks) }
                        VAction(t("vibe.files")) { activate(); view.showScreen(Files) }
                    }
                }
            } else key(group.selected) {
                Column(Modifier.fillMaxSize().clickable(role = Role.Button, onClick = activate)) {
                    view.Preview(page)
                }
            }
        }
    }
}

@Composable private fun VibeMemory.Preview(page: VibeTab) {
    val current = hosts[page.host] ?: VibeHostOverview()
    val state = tabs.snapshot(page, current, onHome)
    if (page.screen != Home && !current.connected) VLabel(t("vibe.offline"))
    val chat = page.screen == Chat
    LazyColumn(Modifier.fillMaxSize(), reverseLayout = chat, contentPadding = PaddingValues(VibeInset),
        verticalArrangement = Arrangement.spacedBy(VibeGap)) {
        when (page.screen) {
            Home -> for ((host, info) in hosts) if (info.connected) items(info.summaries) {
                VLabel(clients[host]?.host?.alias ?: host)
                Text(it.name)
                VStatus(it.status)
            }
            Chat -> {
                drafts[page.key]?.text?.takeIf { it.isNotBlank() }?.let { item { VLabel(it) } }
                items(state?.approvals.orEmpty().asReversed()) {
                    VStatus("waiting")
                    Text(it.body)
                }
                items(state?.messages.orEmpty().asReversed(), key = { it.seq }) {
                    VLabel(if (it.isUserAction) t("vibe.you") else it.agent.ifEmpty { t("vibe.main") })
                    Markdown(it.body, it.blocks, emptyList())
                }
                if (state?.messages.isNullOrEmpty()) item { VLabel(t(if (page.conversation.isNullOrEmpty()) "vibe.first_message" else "vibe.empty")) }
            }
            Tasks -> {
                if (state?.tasks.isNullOrEmpty()) item { VLabel(t("vibe.empty")) }
                items(state?.tasks.orEmpty()) {
                    VStatus(it.status)
                    Text(it.spec.goal.ifEmpty { it.kind })
                }
            }
            Files -> items(trees[page.scope]?.entries.orEmpty()) { Text(it.name) }
            Code -> documents[page.scope to active[page.scope]]?.let { buffer ->
                item { VLabel(buffer.base.file) }
                items(buffer.editor.value.text.lines()) { Text(it, fontFamily = FontFamily.Monospace, fontSize = 13.sp) }
            }
            Changes -> items(changes[page.key]?.files.orEmpty()) { Text(it) }
            Diff -> items(diffs[page.key]?.lines.orEmpty()) { Text(it.text, fontFamily = FontFamily.Monospace, fontSize = 13.sp) }
            Logs -> items(state?.events.orEmpty().asReversed()) { Text(it.body) }
            else -> Unit
        }
    }
}
