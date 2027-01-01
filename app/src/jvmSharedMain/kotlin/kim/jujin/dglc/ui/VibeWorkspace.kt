package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

@Composable internal expect fun rememberVibeExit(): () -> Unit
@Composable internal expect fun VibeBack(enabled: Boolean, back: () -> Unit)
@Composable internal expect fun VibeFilePreview(file: PreviewReference, host: String, close: () -> Unit,
    load: suspend () -> PreviewContent)
@Composable internal expect fun VibeCodeField(buffer: VibeBuffer, modifier: Modifier, readOnly: Boolean)

internal fun timeOf(seconds: Double?) = seconds?.let {
    java.text.SimpleDateFormat("HH:mm:ss", java.util.Locale.ROOT).format(java.util.Date((it * 1000).toLong()))
}.orEmpty()
internal fun VibeSummary.priority() = when {
    approvals > 0 || pendingReviews > 0 -> 1
    status == "failed" -> 2
    status in listOf("running","waiting","stopping") -> 3
    else -> 4
}
/** Only a tap on the project name prefers an unfinished first message over the host's latest chat. */
internal fun VibeMemory.openProjectByName(id: String, project: String) {
    openProject(id, project, if (hasDraft(draftScope(id, project))) "" else null)
}

internal fun VibeMemory.openProject(id: String, project: String, conversation: String? = null) {
    if (!tabs.wide && popup == Projects) {
        search = false
        query = ""
    }
    go(Chat, switching = true)
    host = id
    warning = ""
    pending = command("snapshot", "project" to project, "conversation" to conversation.orEmpty(), "latest" to (conversation == null))
    tabs.show(this)
    refresh++
}
/** Shows the chat that a notification came from, from either mode. */
internal fun AppModel.openVibeChat(host: String, chat: VibeChat) {
    if (!local.value.preferences.vibeMode) modify { it.copy(preferences = it.preferences.copy(vibeMode = true)) }
    vibe.prompt = null
    vibe.sheet = null
    val here = vibe.host == host && !vibe.onHome && !vibe.loadingPage &&
        vibe.overview.project == chat.project && vibe.overview.conversation == chat.conversation
    if (here) vibe.go(Chat) else vibe.openProject(host, chat.project, chat.conversation)
}
internal fun VibeMemory.loadChanges() {
    submit(command("git","workspace" to overview.workspaces.firstOrNull { it.status=="review" }?.id))
}

internal fun VibeMemory.showScreen(target: VibeScreen, tab: Boolean = false) {
    if (target == Files) submit(command("file", "name" to "."))
    if (target == Changes) loadChanges()
    when {
        tabs.wide && target in listOf(Files, Changes) -> {
            docks.explore(target, null)
        }
        tabs.wide && target == Tasks && screen!=Tasks -> {
            docks.inspect(Tasks, null)
        }
        tabs.wide && target in listOf(Logs,Terminal) -> docks.openBottom(target)
        else -> go(target, tab = tab)
    }
}
// A host opened only for setup must not replace the selected terminal.
// The existing probe can be promoted when a session is explicitly opened.
internal fun AppModel.connectVibeHost(profile: HostProfile) {
    if (vibe.sheet?.host == profile.id || vibe.popup == Projects && vibe.browseHost == profile.id) expandHost(profile)
    else open(profile.copy(lastSession = null, lastPane = null))
}

@Composable private fun VibeMemory.Subscribe(model: AppModel, edit: (HostProfile?) -> Unit) {
    val tabs by model.connections.collectAsState()
    val probes by model.hostProbes.collectAsState()
    val local by model.local.collectAsState()
    val visible by model.appVisible.collectAsState()
    val editHost by rememberUpdatedState(edit)
    // Keep polling the active project while a different host is open in the picker.
    val browsing = popup == Projects || sheet != null
    val target = sheet?.host ?: projectHost
    val onHome = this.onHome && !browsing && !(screen == Home && this.tabs.multiple && this.tabs.selected == null)
    LaunchedEffect(tabs) {
        for ((scope, previous) in terminals.toMap()) {
            val open = previous.filter { it in tabs }
            if (open.isEmpty()) terminals.remove(scope) else if (open != previous) terminals[scope] = open
        }
        if (terminal !in tabs) terminal = null
    }
    val saved = local.hosts.associateBy { it.id }
    val connections = sources(tabs, probes)
    // Auto checks use the existing tab-less probe lifecycle. A backgrounded
    // Android app expires them, even when user terminals may stay connected.
    LaunchedEffect(visible, onHome, local.preferences.vibeAuto, local.hosts, local.trust) {
        if (!visible || !onHome) return@LaunchedEffect
        while (true) {
            if (model.appVisible.value) for (id in local.preferences.vibeAuto) {
                val h = saved[id] ?: continue
                if (model.connections.value.any { it.host.id==id }) continue
                if (model.hostProbes.value[id]?.live==true) model.touchProbe(id)
                else if (local.trust.containsKey(h.endpoint) && withContext(Dispatchers.IO) {
                    runCatching { model.credentials.read(h.credentialRef)!=null }.getOrDefault(false)
                } && model.appVisible.value && model.local.value.preferences.vibeMode) model.expandHost(h)
            }
            delay(5000)
        }
    }
    LaunchedEffect(visible, target, onHome, refresh, saved[target]?.endpoint) {
        if (!visible || onHome || target.isEmpty()) return@LaunchedEffect
        val h = saved[target] ?: return@LaunchedEffect
        if (connections[target]==null) {
            val missing = withContext(Dispatchers.IO) { runCatching { model.credentials.read(h.credentialRef)==null }.getOrDefault(true) }
            if (!model.appVisible.value || !model.local.value.preferences.vibeMode || h.id != (sheet?.host ?: projectHost) ||
                model.connections.value.any { it.host.id == h.id } || model.hostProbes.value[h.id]?.live == true) return@LaunchedEffect
            if (missing) editHost(h) else model.connectVibeHost(h)
        }
    }
    LaunchedEffect(visible,connections,host,onHome,refresh,target,browsing,saved.keys) {
        clients.keys.toList().filter { it !in connections }.forEach(::unbind)
        // The profile can be removed long after its last connection disappeared.
        hosts.keys.toList().filter { it !in saved && it !in connections }.forEach { hosts.remove(it) }
        this@Subscribe.tabs.retainHosts(saved.keys)
        if (!visible) return@LaunchedEffect
        while (true) {
            for ((id,client) in connections) {
                bind(client)
                if (source(id) !== client) continue
                val watching = this@Subscribe.tabs.background.any { it.host == id }
                if (!watching && id!=host && id!=target && !onHome && id !in pendingDrafts && hosts[id]?.busy!=true) continue
                val selected = id==host && !this@Subscribe.onHome
                if ((selected || watching || browsing && id==target) && model.appVisible.value) model.touchProbe(id)
                val before = hosts[id]
                // A transient connection check can finish without advancing the overview version.
                val recheck = importRecheck(id)
                val after = if (recheck != null && !client.status.value.checking) 0L else before?.version ?: 0L
                val snapshot = withContext(Dispatchers.Default) {
                    runCatching { client.vibeOverview(after,onHome && before?.busy!=true)
                        ?.let { vibeJson.decodeFromString<VibeHostOverview>(it) } }
                }
                snapshot.onFailure { warning=t("vibe.error") }.getOrNull()?.let { state ->
                    if (recheck !== importRecheck(id) || !receive(client, before, state)) return@let
                    if (selected && state.connected && !state.busy && !loadingPage && id in saved) {
                        project?.let { p ->
                            val recent = RecentProject(p.id,p.name)
                            val prefs = model.local.value.preferences
                            if (prefs.vibeRecent[id]?.firstOrNull() != recent && !prefs.projectHidden(id, p.id)) {
                                runCatching { model.modify { value ->
                                    value.copy(preferences = value.preferences.withRecent(id, recent))
                                } }.onFailure { warning=t("connection.recent_save_failed") }
                            }
                        }
                    }
                }
                if (!onHome && id == target) autoUpdateRunner(client, model.local.value.preferences.vibeRunnerAutoUpdate)
                if (selected && source(id) === client && overview.connected && !overview.busy) submitSelection()
                if (id == projectHost) advanceSessionImport(model)
                if (id == sheet?.host) advanceProjectSheet()
                if (watching && source(id) === client) this@Subscribe.tabs.refresh(this@Subscribe, client)
            }
            delay(250)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun VibeWorkspace(model: AppModel, manual: () -> Unit, settings: () -> Unit, edit: (HostProfile?) -> Unit) {
    val m = model.vibe
    val local by model.local.collectAsState()
    if (local.preferences.vibeYolo == null) {
        VibeIntro(model, manual, settings)
        return
    }
    m.Subscribe(model,edit)
    m.LogFilters()
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    val exit = rememberVibeExit()
    VibeBack(m.prompt == null && m.popup == null && m.sheet == null && (m.screen != Home || m.dirty || m.docks.bottom!=null || m.docks.trayMaximized || m.search)) {
        if (m.search) { m.query="";m.search=false }
        else if (m.screen != Home || m.docks.bottom!=null || m.docks.trayMaximized) { focus.clearFocus(); m.back() }
        else m.ask(t("editor.discard"),context=t("editor.discard_note")) {
            m.documents.clear()
            m.active.clear()
            exit()
        }
    }
    m.Ide(model,manual,settings,edit)
    m.prompt?.let { prompt ->
        val folders = prompt.folders
        if (prompt.sessions != null) {
            m.SessionImportDialog(model, prompt.sessions)
            return@let
        }
        if (prompt.hooks != null) {
            HookReviewDialog(prompt.hooks, prompt.context, { m.prompt = null }) {
                m.prompt = null
                prompt.confirm("")
            }
            return@let
        }
        if (folders?.request != null) {
            m.ProjectFolderDialog(folders)
            return@let
        }
        val roleError = prompt.roleError?.invoke(m.response.text)
        AlertDialog(onDismissRequest = { m.prompt = null }, title = { Text(prompt.label) },
            text = { Column(Modifier.verticalScroll(rememberScrollState())) {
                if (prompt.context.isNotEmpty()) Text(prompt.context)
                if (prompt.hint.isNotEmpty()) OutlinedTextField(m.response, { m.response = it },
                    singleLine = prompt.roleError != null, placeholder = { Text(prompt.hint) })
                if (roleError != null && m.response.text.isNotEmpty()) Text(roleError, color = MaterialTheme.colorScheme.error)
                if (folders != null) {
                    BorderedButton({ m.browseFolders(folders) }, Modifier.fillMaxWidth()) { Text(t("vibe.pick_folder")) }
                    BorderedButton({ m.pickSession(folders) }, Modifier.fillMaxWidth()) { Text(t("vibe.import_session")) }
                }
            } }, confirmButton = { BorderedButton({
                if (m.response.composition == null || prompt.roleError != null) {
                    if (folders == null) m.prompt = null
                    prompt.confirm(m.response.text)
                }
            }, enabled = if (prompt.roleError != null) roleError == null else
                prompt.hint.isEmpty() || m.response.text.isNotBlank()) { Text(prompt.action) } },
            dismissButton = { BorderedButton({ m.prompt = null }) { Text(t("common.cancel")) } })
    }
}

@Composable private fun ProjectSection(icon: ImageVector, title: String, count: Int? = null) {
    val colors = MaterialTheme.colorScheme
    val background = colors.primary.copy(alpha = 0.12f).compositeOver(colors.surface)
    Row(Modifier.fillMaxWidth().background(background).semantics(mergeDescendants = true) { heading() }
        .padding(horizontal = VibeInset, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        UiGlyph(icon, tint = colors.primary)
        Text(title, Modifier.weight(1f), fontSize = 15.sp, lineHeight = 20.sp, fontWeight = FontWeight.Bold)
        if (count != null) VLabel(count.toString(), accent = true)
    }
    HorizontalDivider(color = colors.primary.copy(alpha = 0.5f))
}

@Composable private fun ProjectRow(
    label: String, active: Boolean, modifier: Modifier = Modifier, indent: Dp = VibeInset, click: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Box(modifier.heightIn(min = VibeTarget)
        .background(if (active) colors.secondaryContainer else colors.surface)
        .semantics { selected = active }.clickable(role = Role.Button, onClick = click)
        .padding(start = indent, end = VibeInset), contentAlignment = Alignment.CenterStart) {
        Text(label, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = if (active) colors.primary else colors.onSurface,
            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal)
    }
}

private data class ListedProject(val hostId: String, val alias: String, val id: String, val name: String, val active: Boolean)

internal fun Preferences.projectHidden(host: String, project: String) =
    vibeHiddenProjects[host].orEmpty().any { it.id == project }

private fun Preferences.withRecent(host: String, project: RecentProject): Preferences {
    val items = (listOf(project) + vibeRecent[host].orEmpty().filterNot { it.id == project.id }).take(12)
    return copy(vibeRecent = vibeRecent + (host to items))
}

private fun VibeMemory.setProjectHidden(model: AppModel, p: ListedProject, hide: Boolean) {
    runCatching {
        model.modify { local ->
            val prefs = local.preferences
            val id = p.hostId
            val project = RecentProject(p.id, p.name)
            val hidden = prefs.vibeHiddenProjects[id].orEmpty().filterNot { it.id == p.id }
            val updated = if (hide) {
                val recent = prefs.vibeRecent[id].orEmpty().filterNot { it.id == p.id }
                prefs.copy(
                    vibeHiddenProjects = prefs.vibeHiddenProjects + (id to (listOf(project) + hidden)),
                    vibeRecent = if (recent.isEmpty()) prefs.vibeRecent - id else prefs.vibeRecent + (id to recent),
                )
            } else {
                val remaining = if (hidden.isEmpty()) prefs.vibeHiddenProjects - id else prefs.vibeHiddenProjects + (id to hidden)
                prefs.copy(vibeHiddenProjects = remaining).withRecent(id, project)
            }
            local.copy(preferences = updated)
        }
    }.onFailure { warning = tr("app.settings_save_failed", it.message.orEmpty()) }
}

private fun VibeMemory.listedProjects(local: LocalState, mobile: Boolean): List<ListedProject> = buildList {
    // A search belongs to the page behind the sheet. Dismissing the sheet keeps it intact.
    val filter = if (mobile && popup == Projects) "" else query
    for (hostId in local.preferences.vibeRecent.keys + hosts.keys) {
        val alias = local.hosts.find { it.id == hostId }?.alias ?: clients[hostId]?.host?.alias ?: continue
        // Keep recent order, but use live names when available.
        val names = linkedMapOf<String, String>()
        for (p in local.preferences.vibeRecent[hostId].orEmpty()) names[p.id] = p.name
        for (p in hosts[hostId]?.projects.orEmpty()) names[p.id] = p.name
        for (p in local.preferences.vibeHiddenProjects[hostId].orEmpty()) names.remove(p.id)
        for ((id, name) in names) {
            if (!name.contains(filter, true)) continue
            val entry = ListedProject(hostId, alias, id, name, hostId == host && id == overview.project)
            if (mobile && entry.active) add(0, entry) else add(entry)
        }
    }
}

@Composable private fun VibeMemory.ProjectMenu(p: ListedProject, label: String, remove: () -> Unit) {
    var open by remember(p.hostId, p.id) { mutableStateOf(false) }
    Box {
        VIcon(UiIcons.more, "${t("vibe.project_actions")} · $label", open) { open = true }
        DropdownMenu(open, onDismissRequest = { open = false }) {
            DropdownMenuItem(text = { Text(t("vibe.rename")) }, onClick = {
                open = false
                showProjectSheet(RenameProjectSheet(p.hostId, p.id, p.name))
            })
            DropdownMenuItem(text = { Text(t("vibe.archived_chats")) }, onClick = {
                open = false
                showProjectSheet(ArchiveSheet(p.hostId, p.id, p.name))
            })
            DropdownMenuItem(text = { Text(t("vibe.auto_archive")) }, onClick = {
                open = false
                showProjectSheet(AutoArchiveSheet(p.hostId, p.id, p.name))
            }, trailingIcon = hosts[p.hostId]?.projects?.find { it.id == p.id }?.let { project -> {
                val days = project.autoArchiveDays
                VLabel(if (days == 0) t("vibe.off") else tr("vibe.auto_archive_days", days))
            } })
            HorizontalDivider()
            DropdownMenuItem(text = { Text(t("vibe.remove_from_list"), color = MaterialTheme.colorScheme.error) },
                onClick = {
                    open = false
                    ask(t("vibe.remove_from_list"), context = tr("vibe.remove_from_list_note", label)) { remove() }
                })
        }
    }
}

@Composable private fun VibeMemory.ProjectHeader(p: ListedProject, mobile: Boolean, drafting: Set<String>, remove: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val label = "${p.name} · ${p.alias}"
    // An open project marks its chats one by one.
    val writing = !p.active && drafting.any { it.startsWith(draftScope(p.hostId, p.id)) }
    val draftLabel = t("vibe.draft")
    Row(Modifier.fillMaxWidth().background(colors.surface),
        verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).heightIn(min = VibeTarget)
            .semantics {
                selected = p.active
                if (mobile) contentDescription = label
                if (writing) stateDescription = draftLabel
            }
            .clickable(role = Role.Button) { openProjectByName(p.hostId, p.id) }
            .padding(horizontal = VibeInset, vertical = 6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                UiGlyph(if (p.active) UiIcons.chevronDown else UiIcons.chevronRight,
                    tint = if (p.active) colors.primary else colors.onSurfaceVariant)
                Text(p.name, fontSize = 14.sp, fontWeight = FontWeight.SemiBold,
                    color = if (p.active) colors.primary else colors.onSurface,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            VLabel(p.alias, Modifier.padding(start = 16.dp))
            if (writing) VLabel(draftLabel, Modifier.padding(start = 16.dp), accent = true)
        }
        if (mobile) {
            val newChat = t("vibe.new")
            VerticalDivider(Modifier.height(22.dp))
            NewChat(p, drafting, Modifier.widthIn(max = 144.dp), "$newChat · $label")
        }
        ProjectMenu(p, label, remove)
    }
}

/** The first message of a new chat can wait here while other chats are open. */
@Composable private fun VibeMemory.NewChat(p: ListedProject, drafting: Set<String>, modifier: Modifier, spoken: String? = null) {
    val writing = draftScope(p.hostId, p.id) in drafting
    val draftLabel = t("vibe.draft")
    VAction("＋ ${t("vibe.new")}" + if (writing) "\n$draftLabel" else "", maxLines = if (writing) 3 else 2,
        modifier = modifier.semantics {
            if (spoken != null) contentDescription = spoken
            if (writing) stateDescription = draftLabel
        }) { openProject(p.hostId, p.id, "") }
}

@Composable internal fun VibeMemory.ProjectList(model: AppModel, edit: (HostProfile?) -> Unit) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val scale = LocalDensity.current.fontScale
        // Let the smallest tablet panel give the title the usual indentation space at large font sizes.
        val indent = if (maxWidth < 220.dp && scale > 1.3f) VibeGap else VibeInset + 16.dp
        ProjectListContent(model, edit, stacksCompletedAt(maxWidth, scale), indent)
    }
}

@Composable private fun VibeMemory.ProjectListContent(
    model: AppModel, edit: (HostProfile?) -> Unit, stacked: Boolean, indent: Dp,
) {
    val local by model.local.collectAsState()
    val state = overview
    val target = projectHost
    val setup = projectState
    val client = clients[target]
    val trust = client?.trustRequest?.collectAsState()?.value
    val status = client?.status?.collectAsState()?.value
    val colors = MaterialTheme.colorScheme
    val mobile = !tabs.wide
    val projects = listedProjects(local, mobile)
    val hidden = local.preferences.vibeHiddenProjects.flatMap { (id, items) ->
        val alias = local.hosts.find { it.id == id }?.alias ?: clients[id]?.host?.alias ?: return@flatMap emptyList()
        val current = hosts[id]?.projects.orEmpty().associateBy { it.id }
        items.map { p ->
            ListedProject(id, alias, p.id, current[p.id]?.name ?: p.name, false)
        }
    }
    var showHidden by remember { mutableStateOf(false) }
    // Typing changes a draft all the time, but rarely which chats have one.
    val drafting by remember(this) { derivedStateOf { drafts.keys.filterTo(mutableSetOf(), ::hasDraft).toSet() } }
    LazyColumn(Modifier.fillMaxSize().background(colors.surface)) {
        if (mobile || popup == Projects) item { ProjectSection(UiIcons.projects, t("vibe.projects"), projects.size) }
        for ((index, p) in projects.withIndex()) {
            item {
                if (index > 0) HorizontalDivider()
                ProjectHeader(p, mobile, drafting) { setProjectHidden(model, p, true) }
            }
            if (!p.active) continue
            items(state.conversations.filter { it.archived == 0 }) { c ->
                ChatRow(c, c.id == state.conversation, draftScope(p.hostId, p.id) + c.id in drafting, state.connected, stacked,
                    indent = indent) { openProject(p.hostId, p.id, c.id) }
            }
            if (!mobile) item {
                NewChat(p, drafting, Modifier.fillMaxWidth().padding(start = indent, end = VibeInset))
            }
        }
        if (popup != Projects && !mobile) {
            item { VAction(t("vibe.manage_projects"),modifier=Modifier.fillMaxWidth()) { go(Projects) } }
            return@LazyColumn
        }
        if (hidden.isNotEmpty()) {
            item {
                HorizontalDivider()
                VAction(tr("vibe.hidden_projects", hidden.size), showHidden, Modifier.fillMaxWidth(), maxLines = 2) {
                    showHidden = !showHidden
                }
            }
            if (showHidden) items(hidden) { p ->
                Row(Modifier.fillMaxWidth().padding(horizontal = VibeInset), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(p.name, fontSize = 14.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        VLabel(p.alias)
                    }
                    VAction(t("vibe.show_project"), modifier = Modifier.semantics {
                        contentDescription = "${t("vibe.show_project")} · ${p.name} · ${p.alias}"
                    }) { setProjectHidden(model, p, false) }
                }
            }
        }
        item {
            Spacer(Modifier.height(16.dp))
            ProjectSection(UiIcons.hosts, t("common.hosts"), local.hosts.size)
        }
        item {
            SettingsToggleRow(t("vibe.runner_auto"), local.preferences.vibeRunnerAutoUpdate) { enabled ->
                runCatching {
                    model.modify { it.copy(preferences = it.preferences.copy(vibeRunnerAutoUpdate = enabled)) }
                }.onFailure { warning = tr("app.settings_save_failed", it.message.orEmpty()) }
            }
        }
        items(local.hosts) { h ->
            HorizontalDivider(Modifier.padding(horizontal = VibeInset))
            Row(Modifier.fillMaxWidth().padding(end = VibeInset), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
                ProjectRow(h.alias, h.id == target, Modifier.weight(1f)) {
                    if (runCatching { model.credentials.read(h.credentialRef) }.getOrNull() == null) edit(h)
                    else { if (popup != Projects) go(Projects); browseHost = h.id; refresh++ }
                }
                val auto = h.id in local.preferences.vibeAuto
                VAction(t("vibe.auto"),auto) {
                    fun change() = model.modify { it.copy(preferences = it.preferences.copy(vibeAuto =
                        if (auto) it.preferences.vibeAuto - h.id else it.preferences.vibeAuto + h.id)) }
                    if (auto) change() else ask(t("vibe.auto"),context = t("vibe.confirm_auto")) { change() }
                }
            }
        }
        item { VAction(t("host.add_short"), modifier = Modifier.fillMaxWidth().padding(horizontal = VibeInset)) { edit(null) } }
        item {
            if (target.isNotEmpty()) {
                val alias = local.hosts.find { it.id == target }?.alias ?: client?.host?.alias ?: target
                Spacer(Modifier.height(16.dp))
                ProjectSection(UiIcons.settings, tr("vibe.selected_host", alias))
            }
            Column(Modifier.fillMaxWidth().padding(horizontal = VibeInset, vertical = 4.dp)) {
                when {
                    trust != null -> {
                        Text(tr("workspace.first_connection_prompt", trust.endpoint, trust.fingerprint))
                        VAction(t("workspace.trust_after_verify"), true, Modifier.fillMaxWidth()) { client.trust() }
                    }
                    target.isEmpty() -> Text(t("vibe.connect"), fontSize = 14.sp)
                    !setup.connected -> {
                        Text(setup.error.ifEmpty { status?.message?.ifBlank { null } ?: t("vibe.offline") })
                        VAction(t("workspace.retry_refresh")) {
                            if (client != null) client.retryNow() else refresh++
                        }
                    }
                    !setup.installed -> {
                        Text(setup.runnerNotice)
                        if (setup.error.isNotEmpty() && setup.error != setup.runnerNotice)
                            Text(setup.error, color = colors.error)
                        setup.runnerAction?.let { label ->
                            // Updating the app is the normal way out, so don't highlight a downgrade.
                            VAction(label, setup.runner?.installedNewer != true, Modifier.fillMaxWidth()) {
                                confirmInstall(target, setup)
                            }
                        }
                    }
                    else -> VAction(t("vibe.register"), modifier = Modifier.fillMaxWidth(), style = VActionStyle.Primary) {
                        registerProject()
                    }
                }
            }
        }
    }
}

@Composable private fun SummaryBadge(label: String, attention: Boolean = false) {
    val colors = MaterialTheme.colorScheme
    val background = if (attention) colors.secondaryContainer else colors.surfaceContainerHigh
    val ink = if (attention) colors.onSecondaryContainer else colors.onSurfaceVariant
    Text(label, Modifier.background(background).padding(horizontal = 6.dp, vertical = 2.dp),
        color = ink, fontSize = 12.sp, lineHeight = 16.sp)
}

@Composable private fun VibeSummary.OverviewRow(projectName: String, open: () -> Unit) {
    Column(Modifier.fillMaxWidth().heightIn(min = 56.dp)
        .clickable(role = Role.Button, onClick = open)
        .padding(horizontal = VibeInset, vertical = 6.dp),
        verticalArrangement = Arrangement.Center) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.weight(1f)) {
                Text(name, fontSize = 14.sp, fontWeight = FontWeight.Medium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                VLabel("$projectName · $agent  ${timeOf(time)}")
            }
            Column(horizontalAlignment = Alignment.End) {
                VStatus(if (status == "waiting" && approvals == 0) "waiting_change" else status)
                VLabel("$done/$total")
            }
        }
        val approval = approvals > 0 && status != "waiting"
        if (approval || originalChanged || reviews > 0 || applied > 0) {
            FlowRow(Modifier.fillMaxWidth().padding(top = VibeGap),
                horizontalArrangement = Arrangement.spacedBy(VibeGap),
                verticalArrangement = Arrangement.spacedBy(VibeGap)) {
                if (approval) SummaryBadge(t("vibe.waiting"), attention = true)
                if (pendingReviews > 0) SummaryBadge(tr("vibe.summary_review", pendingReviews), attention = true)
                if (originalChanged) SummaryBadge(t("vibe.summary_original"))
                if (applying > 0) SummaryBadge(tr("vibe.summary_applying", applying))
                if (applied > 0) SummaryBadge(tr("vibe.summary_applied", applied))
                if (previousReviews > 0) SummaryBadge(tr("vibe.summary_previous", previousReviews))
            }
        }
    }
}

@Composable internal fun VibeMemory.Overview(model: AppModel,edit: (HostProfile?) -> Unit, projectsVisible: Boolean) {
    var sort by remember { mutableStateOf(false) }
    var filter by remember { mutableIntStateOf(0) }
    val labels = listOf("vibe.all","vibe.attention","vibe.failed","vibe.running","vibe.recent")
    val rows = hosts.filterValues { it.connected }.flatMap { (id,h) -> h.summaries.map { s ->
        Triple(id,h.projects.find { it.id == s.project }?.name.orEmpty(),s)
    } }.filter { (_,name,r) -> "$name ${r.agent} ${r.status} ${r.name}".contains(query,true) }
    if (query.isEmpty()) HomeUsage()
    if (rows.isEmpty() && query.isEmpty()) {
        VHeading(t("vibe.new_task"))
        if (projectsVisible) VAction(t("vibe.register")) { go(Projects) } else ProjectList(model,edit)
        return
    }
    var choosing by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(start = VibeInset), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
        Column(Modifier.weight(1f)) {
            VLabel("${t("vibe.running")}  ${rows.count { it.third.status == "running" }}", accent = true)
            VLabel("${t("vibe.approval")}  ${rows.sumOf { it.third.approvals }}")
        }
        Box {
            VAction("${t(labels[filter])} ▾", filter != 0, Modifier.widthIn(max = 136.dp)) { choosing = true }
            DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                labels.forEachIndexed { i, label ->
                    DropdownMenuItem(text = { Text(t(label)) }, onClick = { filter = i; choosing = false })
                }
            }
        }
        VAction(t("vibe.sort"), sort) { sort = !sort }
        VIcon(UiIcons.refresh, t("vibe.refresh")) { refresh++ }
    }
    HorizontalDivider()
    LazyColumn(Modifier.fillMaxSize()) {
        if (rows.none { filter == 0 || it.third.priority() == filter }) {
            item { VLabel(t("vibe.empty"), Modifier.padding(VibeInset)) }
        }
        for (i in 1..4) {
            val group = rows.filter { it.third.priority() == i }
            if (group.isEmpty() || (filter != 0 && filter != i)) continue
            item { VHeading(t(labels[i]), group.size) }
            items(if (sort) group.sortedBy { it.second } else group.sortedByDescending { it.third.time }) { (id,name,r) ->
                r.OverviewRow(name) { openProject(id, r.project, r.conversation) }
                HorizontalDivider()
            }
        }
    }
}
