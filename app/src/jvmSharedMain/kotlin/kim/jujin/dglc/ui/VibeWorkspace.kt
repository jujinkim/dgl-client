package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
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
@Composable internal expect fun VibeCodeField(buffer: VibeBuffer, modifier: Modifier, readOnly: Boolean)

internal fun timeOf(seconds: Double?) = seconds?.let {
    java.text.SimpleDateFormat("HH:mm:ss", java.util.Locale.ROOT).format(java.util.Date((it * 1000).toLong()))
}.orEmpty()
internal fun VibeSummary.priority() = when {
    approvals + reviews > 0 -> 1
    status == "failed" -> 2
    status in listOf("running","waiting","stopping") -> 3
    else -> 4
}
internal fun VibeMemory.openProject(id: String, project: String, conversation: String? = null) {
    go(Chat, switching = true)
    host = id
    warning = ""
    pending = command("snapshot", "project" to project, "conversation" to conversation.orEmpty(), "latest" to (conversation == null))
    tabs.show(this)
    refresh++
}
internal fun VibeMemory.showScreen(target: VibeScreen) {
    if (target == Files) submit(command("file", "name" to "."))
    if (target == Changes) submit(command("git", "workspace" to overview.workspaces.firstOrNull { it.status=="review" }?.id))
    go(target)
}
@Composable private fun VibeMemory.Subscribe(model: AppModel, edit: (HostProfile?) -> Unit) {
    val tabs by model.connections.collectAsState()
    val probes by model.hostProbes.collectAsState()
    val local by model.local.collectAsState()
    val visible by model.appVisible.collectAsState()
    val editHost by rememberUpdatedState(edit)
    // The full-screen list on a phone has the same summary lease as the home panel.
    val onHome = this.onHome && !(screen == Home && this.tabs.multiple && this.tabs.selected == null)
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
    LaunchedEffect(visible, host, onHome, refresh, saved[host]?.endpoint) {
        if (!visible || onHome || host.isEmpty()) return@LaunchedEffect
        val h = saved[host] ?: return@LaunchedEffect
        if (connections[host]==null) {
            val missing = withContext(Dispatchers.IO) { runCatching { model.credentials.read(h.credentialRef)==null }.getOrDefault(true) }
            if (!model.appVisible.value || !model.local.value.preferences.vibeMode || h.id != host ||
                model.connections.value.any { it.host.id == h.id } || model.hostProbes.value[h.id]?.live == true) return@LaunchedEffect
            if (missing) editHost(h) else model.open(h.copy(lastSession=null,lastPane=null))
        }
    }
    LaunchedEffect(visible,connections,host,onHome,refresh) {
        clients.keys.toList().filter { it !in connections }.forEach { id ->
            unbind(id)
            if (id !in saved) hosts.remove(id)
        }
        if (!visible) return@LaunchedEffect
        while (true) {
            for ((id,client) in connections) {
                bind(client)
                if (source(id) !== client) continue
                val watching = this@Subscribe.tabs.background.any { it.host == id }
                if (!watching && id!=host && !onHome && id !in pendingDrafts && hosts[id]?.busy!=true) continue
                val selected = id==host && !onHome
                if ((selected || watching) && model.appVisible.value) model.touchProbe(id)
                val before = hosts[id]
                val snapshot = withContext(Dispatchers.Default) {
                    runCatching { client.vibeOverview(before?.version ?: 0,onHome && before?.busy!=true)
                        ?.let { vibeJson.decodeFromString<VibeHostOverview>(it) } }
                }
                snapshot.onFailure { warning=t("vibe.error") }.getOrNull()?.let { state ->
                    if (!receive(client, before, state)) return@let
                    if (selected && state.connected && !state.busy && pending==null && id in saved) {
                        project?.let { p ->
                            val recent = RecentProject(p.id,p.name)
                            if (model.local.value.preferences.vibeRecent[id]?.firstOrNull()!=recent) {
                                runCatching { model.modify { value ->
                                    val all=value.preferences.vibeRecent
                                    val items=(listOf(recent)+all[id].orEmpty().filterNot { it.id==p.id }).take(12)
                                    value.copy(preferences=value.preferences.copy(vibeRecent=all+(id to items)))
                                } }.onFailure { warning=t("connection.recent_save_failed") }
                            }
                            if (screen==Projects && prompt?.sessions == null && before?.project!=p.id && state.ack.isNotEmpty()) go(Chat)
                        }
                    }
                }
                if (selected && source(id) === client && overview.connected && !overview.busy) submitSelection()
                if (selected) advanceSessionImport(model)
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
    val s = m.overview
    m.Subscribe(model,edit)
    m.LogFilters()
    val client = m.clients[m.host]
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    val exit = rememberVibeExit()
    VibeBack(m.prompt == null && (m.screen != Home || m.dirty)) {
        if (m.screen != Home) { focus.clearFocus(); m.back() }
        else m.ask(t("editor.discard"),context=t("editor.discard_note")) {
            m.documents.clear()
            m.active.clear()
            exit()
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth >= 840.dp
        SideEffect { m.tabs.resize(wide, m) }
        val grouped = wide && m.screen !in listOf(Terminal, HomeLogs, Projects, Settings)
        val split = grouped && m.tabs.multiple
        val medium = !wide && maxWidth >= 600.dp
        val triple = maxWidth >= 1200.dp
        val openingLog = m.openingLog
        val switching = grouped && m.loadingPage && !m.onHome
        val projectMode = !switching && openingLog == null && !m.onHome && m.screen !in listOf(Projects,Settings) && m.project != null
        val code = m.screen in listOf(Code,Diff)
        val compact = maxHeight < 420.dp
        val showNavigation = !compact || (projectMode && maxHeight >= 240.dp)
        val dock = !split && triple && maxHeight >= 620.dp && projectMode && m.screen !in listOf(Terminal, Logs)
        val sideChat = wide && !switching && !split && code
        val searchable = m.screen in listOf(Home, Projects, Chat, Changes, Files) ||
            (m.screen == Tasks && m.project == null) || sideChat
        val sideProjects = wide && (!code || triple || split) && m.screen !in listOf(Terminal,Logs,HomeLogs,Settings,Projects)
        Column(Modifier.fillMaxSize()) {
            if (!compact || !projectMode) Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                .background(MaterialTheme.colorScheme.surfaceContainer).padding(end = VibeInset),
                verticalAlignment = Alignment.CenterVertically) {
                if (m.screen == Home) VIcon(UiIcons.projects, t("vibe.projects")) { m.go(Projects) }
                else VIcon(UiIcons.arrowLeft, t("vibe.previous")) { focus.clearFocus(); m.back() }
                Column(Modifier.weight(1f).padding(start=6.dp)) {
                    val title = if (switching) t("vibe.projects") else when (m.screen) {
                        Home -> "DGL · ${t("vibe.home")}"
                        HomeLogs -> t("vibe.home_logs")
                        Projects -> t("vibe.projects")
                        Tasks -> t("vibe.tasks")
                        Files -> t("vibe.files")
                        Code -> m.current?.base?.file ?: t("vibe.code")
                        Changes, Diff -> t("vibe.changes")
                        Logs -> t("vibe.logs")
                        Terminal -> t("vibe.shell")
                        Settings -> t("vibe.setup")
                        else -> m.chat?.name ?: t("vibe.new")
                    }
                    Text(openingLog?.source ?: title,fontSize = 14.sp,fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (!switching && !m.onHome && openingLog == null) VLabel(listOfNotNull(m.project?.name, client?.host?.alias).joinToString(" · "))
                }
                if (searchable) VIcon(UiIcons.search, t("vibe.search"), m.search) {
                    m.search = !m.search
                    m.query = ""
                }
                VAction(t("vibe.manual")) { manual() }
            }
            if (!compact || !projectMode) HorizontalDivider()
            if (m.search && searchable) OutlinedTextField(m.query, { m.query = it }, Modifier.fillMaxWidth(), singleLine = true,
                placeholder = { Text(t("vibe.search")) })
            if (s.busy || openingLog != null) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (openingLog != null) return@Column
            val error = m.warning.ifEmpty { if (m.onHome || s.error == t("vibe.offline")) "" else s.error }
            if (projectMode && !s.connected) VAction(t("vibe.offline"),true) { m.go(Projects) }
            if (error.isNotEmpty()) Text(error,Modifier.padding(horizontal = 8.dp),fontSize = 13.sp,color = MaterialTheme.colorScheme.error)
            Row(Modifier.weight(1f).fillMaxWidth()) {
                if (sideProjects) {
                    Column(Modifier.width(232.dp).background(MaterialTheme.colorScheme.surfaceContainer)) {
                        if (switching) m.ProjectList(model, edit) else when (m.screen) {
                            Code -> m.FilesView()
                            Diff -> m.ChangeList()
                            else -> m.ProjectList(model, edit)
                        }
                    }
                    VerticalDivider()
                }
                val page: @Composable ColumnScope.() -> Unit = {
                    if (switching) {
                        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Text(t("vibe.connect")) }
                    } else when (m.screen) {
                        Home -> {
                            val dockHome = wide && !compact
                            val expanded = dockHome && m.homeLogPanel
                            Column(Modifier.weight(1f)) { m.Overview(model,edit,sideProjects) }
                            HorizontalDivider()
                            Row(Modifier.fillMaxWidth().heightIn(min=48.dp)
                                .background(MaterialTheme.colorScheme.surfaceContainerLow)
                                .semantics { selected = expanded }
                                .clickable(role = Role.Button) {
                                    if (dockHome) m.homeLogPanel = !m.homeLogPanel else m.go(HomeLogs)
                                }.padding(horizontal=12.dp), verticalAlignment=Alignment.CenterVertically) {
                                Text(t("vibe.home_logs"), Modifier.weight(1f), fontSize=14.sp, fontWeight=FontWeight.SemiBold)
                                Text(if (!dockHome) "›" else if (expanded) "▾" else "▴", Modifier.clearAndSetSemantics {})
                            }
                            if (expanded) Column(Modifier.weight(0.8f)) { m.LogView(docked = true) }
                        }
                        HomeLogs -> m.LogView()
                        Projects -> m.ProjectList(model,edit)
                        Chat, Models, Approval -> if (m.project != null && m.pending==null) m.Conversation() else m.ProjectList(model,edit)
                        Tasks -> if (m.project != null) m.TaskList() else m.Overview(model,edit,sideProjects)
                        Files -> m.FilesView()
                        Code -> m.Editor()
                        Changes -> m.ChangeList()
                        Diff -> m.DiffView()
                        Settings -> m.AgentSettings(settings)
                        Logs -> m.LogView()
                        Terminal -> m.TerminalPane(model,local.preferences)
                    }
                }
                Column(Modifier.weight(1f)) {
                    if (grouped) VibeGroups(m, page) else page()
                }
                if (sideChat || (!switching && !split && triple && m.screen == Chat)) {
                    VerticalDivider()
                    Column(Modifier.width(336.dp)) {
                        if (sideChat) m.Conversation() else m.TaskList()
                    }
                }
            }
            if (dock && m.logPanel) {
                HorizontalDivider()
                Column(Modifier.fillMaxWidth().height(180.dp)) {
                    m.LogView(docked = true)
                }
            }
            // A short landscape or split window still needs a route out of the project.
            // Reserve the last few rows for editing when the keyboard covers most of it.
            if (showNavigation && !switching && m.screen !in listOf(Terminal,HomeLogs)) {
                HorizontalDivider()
                m.Navigation(this@BoxWithConstraints.maxWidth, projectMode, compact, dock, manual) {
                    focus.clearFocus()
                    m.back()
                }
            }
        }
        if (medium && m.projectSheet) {
            ModalBottomSheet(onDismissRequest = { m.projectSheet = false }) {
                m.ProjectList(model,edit)
            }
        }
    }
    if (m.screen in listOf(Models,Approval)) ModalBottomSheet(onDismissRequest = m::back) {
        if (m.screen == Models) m.ModelPicker() else LazyColumn {
            items(s.approvals, key = { it.id }) { m.ApprovalRequest(it) }
        }
    }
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
        AlertDialog(onDismissRequest = { m.prompt = null }, title = { Text(prompt.label) },
            text = { Column(Modifier.verticalScroll(rememberScrollState())) {
                if (prompt.context.isNotEmpty()) Text(prompt.context)
                if (prompt.hint.isNotEmpty()) OutlinedTextField(m.response, { m.response = it }, placeholder = { Text(prompt.hint) })
                if (folders != null) {
                    BorderedButton({ m.browseFolders(folders) }, Modifier.fillMaxWidth()) { Text(t("vibe.pick_folder")) }
                    BorderedButton({ m.pickSession(folders) }, Modifier.fillMaxWidth()) { Text(t("vibe.import_session")) }
                }
            } }, confirmButton = { BorderedButton({
                if (m.response.composition == null) {
                    if (folders == null) m.prompt = null
                    prompt.confirm(m.response.text)
                }
            }, enabled = prompt.hint.isEmpty() || m.response.text.isNotBlank()) { Text(prompt.label) } },
            dismissButton = { BorderedButton({ m.prompt = null }) { Text(t("common.cancel")) } })
    }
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

@Composable private fun VibeMemory.ProjectList(model: AppModel, edit: (HostProfile?) -> Unit) {
    val local by model.local.collectAsState()
    val state = overview
    val client = clients[host]
    val trust = client?.trustRequest?.collectAsState()?.value
    val status = client?.status?.collectAsState()?.value
    val colors = MaterialTheme.colorScheme
    LazyColumn(Modifier.fillMaxSize().background(colors.surface)) {
        if (screen != Projects) item { VHeading(t("vibe.projects")) }
        for (id in (local.preferences.vibeRecent.keys + hosts.keys).distinct()
            .filter { id -> id in clients || local.hosts.any { it.id == id } }) {
            val alias = local.hosts.find { it.id == id }?.alias ?: clients[id]?.host?.alias ?: id
            val live = hosts[id]?.projects.orEmpty().associateBy { it.id }
            val projects = local.preferences.vibeRecent[id].orEmpty().map {
                live[it.id]?.let { current -> RecentProject(current.id, current.name) } ?: it
            } + live.values.map { RecentProject(it.id,it.name) }
            for (p in projects.distinctBy { it.id }.filter { it.name.contains(query,true) }) {
                val active = id == host && p.id == state.project
                item {
                    Column(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                        .background(if (active) colors.surfaceContainer else colors.surface)
                        .semantics { selected = active }.clickable(role = Role.Button) { openProject(id, p.id) }
                        .padding(horizontal = VibeInset, vertical = 6.dp)) {
                        Text((if (active) "▾  " else "▸  ") + p.name, fontSize = 14.sp,
                            fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        VLabel(alias, Modifier.padding(start = 16.dp))
                    }
                    if (!active) HorizontalDivider()
                }
                if (active) {
                    items(state.conversations) { c ->
                        ProjectRow((if (c.archived > 0) "◌  " else "") + c.name, c.id == state.conversation,
                            Modifier.fillMaxWidth(), indent = VibeInset + 16.dp) { openProject(id, p.id, c.id) }
                    }
                    item {
                        VAction("＋ ${t("vibe.new")}", modifier = Modifier.fillMaxWidth()
                            .padding(start = VibeInset + 16.dp, end = VibeInset)) { openProject(id, p.id, "") }
                        HorizontalDivider()
                    }
                }
            }
        }
        item { VHeading(t("common.hosts")) }
        items(local.hosts) { h ->
            Row(Modifier.fillMaxWidth().padding(end = VibeInset), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
                ProjectRow(h.alias, h.id == host, Modifier.weight(1f)) {
                    if (runCatching { model.credentials.read(h.credentialRef) }.getOrNull() == null) edit(h)
                    else { if (screen != Projects) go(Projects); host = h.id; pending = null; refresh++ }
                }
                val auto = h.id in local.preferences.vibeAuto
                VAction(t("vibe.auto"),auto) {
                    fun change() = model.modify { it.copy(preferences = it.preferences.copy(vibeAuto =
                        if (auto) it.preferences.vibeAuto - h.id else it.preferences.vibeAuto + h.id)) }
                    if (auto) change() else ask(t("vibe.auto"),context = t("vibe.confirm_auto")) { change() }
                }
            }
            HorizontalDivider()
        }
        item { VAction(t("host.add_short"), modifier = Modifier.fillMaxWidth().padding(horizontal = VibeInset)) { edit(null) } }
        item {
            if (host.isNotEmpty()) VHeading(local.hosts.find { it.id == host }?.alias ?: client?.host?.alias ?: host)
            Column(Modifier.fillMaxWidth().padding(horizontal = VibeInset, vertical = 4.dp)) {
                when {
                    trust != null -> {
                        Text(tr("workspace.first_connection_prompt", trust.endpoint, trust.fingerprint))
                        VAction(t("workspace.trust_after_verify"), true, Modifier.fillMaxWidth()) { client.trust() }
                    }
                    host.isEmpty() -> Text(t("vibe.connect"), fontSize = 14.sp)
                    !state.connected -> {
                        Text(status?.message?.ifBlank { null } ?: t("vibe.offline"))
                        VAction(t("workspace.retry_refresh")) {
                            if (client != null) client.retryNow() else refresh++
                        }
                    }
                    !state.installed -> VAction(t("vibe.install"), true, Modifier.fillMaxWidth()) {
                        confirm("vibe.install", command("install"), t("vibe.consent"))
                    }
                    else -> VAction(t("vibe.register"), modifier = Modifier.fillMaxWidth(), style = VActionStyle.Primary) {
                        registerProject()
                    }
                }
            }
        }
    }
}

@Composable private fun VibeMemory.Overview(model: AppModel,edit: (HostProfile?) -> Unit, projectsVisible: Boolean) {
    var sort by remember { mutableStateOf(false) }
    var filter by remember { mutableIntStateOf(0) }
    val labels = listOf("vibe.all","vibe.attention","vibe.failed","vibe.running","vibe.recent")
    val rows = hosts.filterValues { it.connected }.flatMap { (id,h) -> h.summaries.map { s ->
        Triple(id,h.projects.find { it.id == s.project }?.name.orEmpty(),s)
    } }.filter { (_,name,r) -> "$name ${r.agent} ${r.status} ${r.name}".contains(query,true) }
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
                Row(Modifier.fillMaxWidth().heightIn(min = 56.dp)
                    .clickable(role = Role.Button) { openProject(id, r.project, r.conversation) }
                    .padding(horizontal = VibeInset, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Column(Modifier.weight(1f)) {
                        Text(r.name, fontSize = 14.sp, fontWeight = FontWeight.Medium,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                        VLabel("$name · ${r.agent}  ${timeOf(r.time)}")
                    }
                    Column(horizontalAlignment = Alignment.End) {
                        VStatus(if (r.approvals > 0) "waiting" else if (r.reviews > 0) "review" else r.status)
                        VLabel("${r.done}/${r.total}")
                    }
                }
                HorizontalDivider()
            }
        }
    }
}
