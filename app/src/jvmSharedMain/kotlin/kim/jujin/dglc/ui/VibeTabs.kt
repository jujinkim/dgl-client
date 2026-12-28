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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.WorkspaceRepository
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private const val PreviewRows = 32

internal data class VibeTab(val screen: VibeScreen, val host: String, val project: String, val conversation: String?) {
    val scope get() = "$host:$project"
    val key get() = "$scope:$conversation"
    val usesSnapshot get() = conversation != null && (screen == Chat || screen == Tasks || screen == Logs)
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
    // Shrinking the window hides the strip, but keeps its target until compact navigation.
    private var compactTab by mutableStateOf(false)
    val foreground get() = if (wide || compactTab) selected else null
    private var visible by mutableStateOf(emptySet<String>())
    val background get() = if (!multiple) emptyList() else visible.mapNotNull { id ->
        if (id == workspace.activeGroup) null else pages[workspace.groups[id]?.selected]?.takeIf { it.screen != Home }
    }
    private val snapshots = mutableStateMapOf<String, VibeHostOverview>()
    private var savedHosts: Set<String>? = null
    fun page(id: String?) = pages[id]

    fun resize(wide: Boolean, view: VibeMemory) {
        if (this.wide == wide) return
        this.wide = wide
        if (!wide) {
            compactTab = selected != null
            showing(emptySet())
        } else if (!compactTab && (view.screen != Home || !multiple || selected != null || pages.isEmpty())) show(view)
    }

    fun showing(groups: Set<String>) {
        visible = groups
    }

    // A deleted profile may still have a live terminal. Don't refill its preview on a later poll.
    fun retainHosts(saved: Set<String>) {
        if (savedHosts == saved) return
        savedHosts = saved.toSet()
        pruneSnapshots()
    }

    private fun VibeTab.cacheable() = usesSnapshot && savedHosts?.contains(host) != false

    // Visibility controls polling. A hidden tab still owns its last preview.
    private fun pruneSnapshots() {
        if (snapshots.isEmpty()) return
        val keep = pages.values.filter { it.cacheable() }.mapTo(mutableSetOf()) { it.key }
        snapshots.keys.toList().filterNot { it in keep }.forEach { snapshots.remove(it) }
    }

    fun show(view: VibeMemory) {
        compactTab = false
        if (!wide || view.screen !in listOf(Home, Chat, Tasks, Files, Code, Changes, Diff, Logs)) return
        val page = view.requestedPage?.copy(screen = view.screen)
            ?: VibeTab(view.screen, view.host, view.overview.project, view.overview.conversation)
        val tab = pages.entries.find { it.value.samePage(page) }?.key ?: (++next).toString()
        pages[tab] = page
        workspace = workspace.add(tab)
    }

    // A shortcut still owns its reply while a resize hides the tab strip.
    fun resolved(target: VibeTab, state: VibeHostOverview) {
        if (target.conversation != null || target.project != state.project || target != selected) return
        replaceConversation(target, state.conversation)
    }

    fun deleted(key: String, project: String) {
        val page = selected ?: return
        if (page.key != key || page.project != project || page.conversation.isNullOrEmpty()) return
        replaceConversation(page, "")
    }

    // Reuse the group of an already open conversation instead of duplicating it.
    private fun replaceConversation(page: VibeTab, conversation: String) {
        val id = workspace.activeTab ?: return
        if (page.screen == Home) return
        val updated = page.copy(conversation = conversation)
        val existing = pages.entries.find { it.key != id && it.value.samePage(updated) }?.key
        if (existing == null) pages[id] = updated else {
            pages.remove(id)
            workspace = workspace.close(id).select(existing)
            pages[existing] = updated
        }
        pruneSnapshots()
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
        pruneSnapshots()
    }

    fun change(view: VibeMemory, transform: (WorkspaceState) -> WorkspaceState) {
        val before = workspace
        val after = transform(before)
        if (before == after) {
            if (view.loadingPage && view.pending == null && !view.overview.busy) selected?.let(view::activatePage)
            return
        }
        workspace = after
        pages.keys.toList().filter { after.groupOf(it) == null }.forEach { pages.remove(it) }
        pruneSnapshots()
        if (before.activeTab != after.activeTab || before.activeGroup != after.activeGroup && after.activeTab == null)
            view.activatePage(selected)
        if (before.root != after.root) runCatching { geometry?.save(after.root) }.onFailure {
            view.warning = t("app.workspace_layout_save_failed")
        }
    }

    fun remember(host: String, state: VibeHostOverview, preview: Boolean = false) {
        val page = pages.values.find { it.host == host && it.cacheable() && it.matches(state) } ?: return
        val previous = snapshots[page.key]
        if (preview && previous != null && state.seq < previous.seq) return
        // Native previews omit project and conversation metadata. Keep only this
        // page's labels and recent activity, never a foreground command receipt.
        snapshots[page.key] = VibeHostOverview(
            project = page.project, conversation = state.conversation,
            projects = state.projects.filter { it.id == page.project }.ifEmpty { previous?.projects.orEmpty() },
            conversations = state.conversations.filter { it.id == page.conversation }.ifEmpty { previous?.conversations.orEmpty() },
            messages = state.messages.takeLast(PreviewRows), events = state.events.takeLast(PreviewRows),
            tasks = state.tasks, approvals = state.approvals, status = state.status, seq = state.seq,
            version = if (preview) state.version else 0,
        )
    }

    fun snapshot(page: VibeTab, state: VibeHostOverview? = null, summary: Boolean = false): VibeHostOverview? {
        if (!page.usesSnapshot) return null
        val live = state?.takeIf { page.matches(it) }
        return if (summary) snapshots[page.key] ?: live else live ?: snapshots[page.key]
    }

    suspend fun refresh(view: VibeMemory, client: ClientConnection) {
        val host = client.host.id
        val generation = client.generation
        val state = view.hosts[host] ?: return
        for (page in background.filter { it.cacheable() }.distinctBy { it.key }) {
            // An explicit new chat has only local data until its first send.
            if (page.host != host || (!view.onHome && page.matches(state)) || page.conversation.isNullOrEmpty()) continue
            val after = snapshots[page.key]?.version ?: 0
            val result = withContext(Dispatchers.Default) {
                runCatching { client.vibePreview(page.project, page.conversation, after)
                    ?.let { vibeJson.decodeFromString<VibeHostOverview>(it) } }.getOrNull()
            } ?: continue
            if (view.source(host) !== client || client.generation != generation) return
            if (page in background && page.matches(result)) remember(host, result, preview = true)
        }
    }
}

private fun VibeMemory.chatTitle(page: VibeTab): String = when (page.conversation) {
    null -> t("vibe.chat")
    "" -> t("vibe.new")
    else -> previewChat(page)?.name?.takeIf { it.isNotEmpty() }
        ?: hosts[page.host]?.summaries?.find { it.project == page.project && it.conversation == page.conversation }?.name
        ?: page.conversation
}

private fun VibeMemory.tabTitle(page: VibeTab): String {
    if (page.screen == Home) return t("vibe.home")
    val state = hosts[page.host]
    val name = when (page.screen) {
        Chat -> chatTitle(page)
        Tasks -> t("vibe.tasks")
        Files, Code -> t("vibe.files")
        Changes, Diff -> t("vibe.changes")
        Logs -> t("vibe.logs")
        else -> t("vibe.project")
    }
    val project = state?.projects?.find { it.id == page.project }?.name
        ?: tabs.snapshot(page)?.projects?.firstOrNull()?.name ?: page.project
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
                    if (current) {
                        VAction(t("vibe.projects")) { view.go(Projects) }
                        if (view.project != null) {
                            VAction(t("vibe.new")) { view.openProject(view.host, view.overview.project, "") }
                            VAction(t("vibe.tasks")) { view.go(Tasks) }
                            VAction(t("vibe.files")) { view.showScreen(Files) }
                        }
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

// Keep the transcript readable without the active renderer's selection, copy or file actions.
@Composable private fun PreviewMessage(message: VibeMessage, connected: Boolean) {
    message.exchange?.takeUnless { message.isAside }?.let { x ->
        ExchangeCard(message, x) { ExchangeExcerpt(x.excerpt.ifEmpty { message.body }) }
        return
    }
    val colors = MaterialTheme.colorScheme
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (!message.isUserAction) AgentLogo(message.agent, 14.dp)
        if (message.isAside) AsideTag()
        VLabel(if (message.isUserAction) t("vibe.you") else message.author.ifEmpty { t("vibe.main") })
        DeliveryLabel(message, connected)
    }
    if (message.blocks.isEmpty()) Text(message.body, fontSize = 14.sp, lineHeight = 20.sp)
    for (block in message.blocks) when (block) {
        is VibeBlock.Text -> Text(remember(block, colors) { styledSpans(block.spans, colors) }, fontSize = 14.sp, lineHeight = 20.sp)
        is VibeBlock.Code -> Text(block.text, Modifier.fillMaxWidth().background(colors.surfaceContainer).padding(VibeGap),
            fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 18.sp)
        is VibeBlock.Table -> for (row in block.rows) Row(Modifier.fillMaxWidth()) {
            for (cell in row) Text(styledSpans(cell, colors), Modifier.weight(1f).padding(VibeGap),
                fontSize = 13.sp, lineHeight = 18.sp)
        }
    }
}

@Composable private fun VibeMemory.ChatPreview(page: VibeTab, current: VibeHostOverview, state: VibeHostOverview?) {
    val colors = MaterialTheme.colorScheme
    val profile = previewProfile(page)
    val draft = drafts[page.key]?.text.orEmpty()
    val rows = remember(state?.messages) { vibeChatRows(state?.messages.orEmpty()).takeLast(PreviewRows).asReversed() }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val compact = maxHeight < 200.dp
        val authorWidth = maxWidth * 0.45f
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().background(colors.surfaceContainer).padding(VibeInset, VibeGap),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
                Text(chatTitle(page), Modifier.weight(1f).semantics { heading() }, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, fontSize = 14.sp, lineHeight = 19.sp, fontWeight = FontWeight.SemiBold)
                if (!current.connected) VLabel(t("vibe.offline")) else state?.let { VStatus(it.status) }
            }
            LazyColumn(Modifier.fillMaxWidth().weight(1f), reverseLayout = true,
                contentPadding = PaddingValues(VibeInset, VibeGap), verticalArrangement = Arrangement.spacedBy(VibeGap)) {
                items(state?.approvals.orEmpty().asReversed()) {
                    VStatus("waiting")
                    Text(it.body)
                }
                items(rows, key = { it.id }) { row ->
                    when (row) {
                        is VibeChatRow.Tools -> ToolGroup(row, current.connected)
                        is VibeChatRow.Message -> {
                            val msg = row.message
                            if (msg.role == "tool" && msg.exchange == null)
                                ToolRow(msg, msg.toolAuthor(state?.tasks.orEmpty()), msg.toolState(current.connected), authorWidth)
                            else PreviewMessage(msg, current.connected)
                        }
                    }
                }
                if (state == null && page.conversation != "") notice("preview.loading")
                else if (state?.messages.isNullOrEmpty() && state?.approvals.isNullOrEmpty()) item {
                    Text(startHint(profile, current.takeIf { it.project == page.project }),
                        fontSize = 14.sp, lineHeight = 19.sp, color = colors.onSurfaceVariant)
                }
            }
            // Plain text keeps focus, IME, and all actions on the active page.
            Column(Modifier.fillMaxWidth().padding(if (compact) VibeGap else 8.dp)
                .background(colors.surfaceContainerLowest).border(1.dp, colors.outlineVariant)
                .padding(horizontal = 8.dp, vertical = VibeGap)) {
                Text(draft.ifEmpty { t("vibe.message") }, Modifier.fillMaxWidth().heightIn(min = if (compact) 20.dp else 40.dp),
                    fontSize = 14.sp, lineHeight = 20.sp, maxLines = if (compact) 1 else 3, overflow = TextOverflow.Ellipsis,
                    color = if (draft.isEmpty()) colors.onSurfaceVariant else colors.onSurface)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
                    VLabel(profile.ifEmpty { t("vibe.choose") }, Modifier.weight(1f), accent = true)
                    VLabel(t("vibe.read"))
                }
            }
        }
    }
}

private fun LazyListScope.notice(label: String) = item { VLabel(t(label)) }

@Composable private fun VibeMemory.Preview(page: VibeTab) {
    val current = hosts[page.host] ?: VibeHostOverview()
    val state = tabs.snapshot(page, current, onHome)
    if (page.screen == Chat && page.conversation != null) {
        ChatPreview(page, current, state)
        return
    }
    if (page.screen != Home && !current.connected) VLabel(t("vibe.offline"))
    // A project shortcut has no resolved chat and must not borrow the new chat's draft.
    if (page.screen != Home && page.conversation == null) {
        VLabel(t("preview.loading"), Modifier.padding(VibeInset))
        return
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(VibeInset),
        verticalArrangement = Arrangement.spacedBy(VibeGap)) {
        when (page.screen) {
            Home -> {
                if (hosts.values.none { it.connected && it.summaries.isNotEmpty() }) notice("vibe.empty")
                for ((host, info) in hosts) if (info.connected) items(info.summaries) {
                    VLabel(clients[host]?.host?.alias ?: host)
                    Text(it.name)
                    VStatus(it.status)
                }
            }
            Tasks -> {
                if (state?.tasks.isNullOrEmpty()) notice(if (state == null && page.conversation != "") "preview.loading" else "vibe.empty")
                items(state?.tasks.orEmpty()) {
                    VStatus(it.status)
                    Text(it.spec.goal.ifEmpty { it.kind })
                }
            }
            Files, Code -> {
                val buffer = if (page.screen == Code) documents[page.scope to active[page.scope]] else null
                if (buffer != null) {
                    item { VLabel(buffer.base.file) }
                    items(buffer.editor.value.text.lines()) { Text(it, fontFamily = FontFamily.Monospace, fontSize = 13.sp) }
                } else {
                    val tree = trees[page.scope]
                    if (tree?.entries.isNullOrEmpty()) notice(if (tree == null) "vibe.open_tree" else "files.empty")
                    items(tree?.entries.orEmpty()) { Text(it.name) }
                }
            }
            Changes, Diff -> {
                val diff = if (page.screen == Diff) diffs[page.key] else null
                if (diff != null) {
                    item { VLabel(diff.file) }
                    if (diff.lines.isEmpty()) notice("vibe.clean")
                    items(diff.lines) { Text(it.text, fontFamily = FontFamily.Monospace, fontSize = 13.sp) }
                } else {
                    val git = changes[page.key]
                    val files = git?.files.orEmpty().ifEmpty { git?.changes.orEmpty().map { it.name } }
                    if (files.isEmpty() && git?.modules.isNullOrEmpty()) notice(if (git == null) "preview.loading" else "vibe.clean")
                    items(files) { Text(it) }
                    items(git?.modules.orEmpty()) { Text(it.str("path")) }
                }
            }
            Logs -> {
                if (state?.events.isNullOrEmpty()) notice(if (state == null && page.conversation != "") "preview.loading" else "vibe.empty")
                items(state?.events.orEmpty().asReversed()) { Text(it.body) }
            }
            else -> Unit
        }
    }
}
