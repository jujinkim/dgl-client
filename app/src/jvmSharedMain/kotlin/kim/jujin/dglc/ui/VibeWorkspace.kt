package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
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

@Composable internal fun VAction(label: String, selected: Boolean = false, modifier: Modifier = Modifier, click: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Box(modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)
        .background(if (selected) colors.secondaryContainer else Color.Transparent)
        .semantics { this.selected = selected }
        .clickable(role = Role.Button, onClick = click).padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center) {
        Text(label, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = if (selected) colors.primary else colors.onSurface,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal)
    }
}
@Composable internal fun VStrip(content: @Composable RowScope.() -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).horizontalScroll(rememberScrollState()),
        verticalAlignment = Alignment.CenterVertically, content = content)
}
@Composable internal fun VLabel(text: String, modifier: Modifier = Modifier, accent: Boolean = false) {
    Text(text, modifier, fontSize = 12.sp, lineHeight = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
        color = if (accent) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
}
@Composable internal fun VHeading(label: String) {
    Text(label,Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer).padding(10.dp,5.dp),
        fontSize = 13.sp,fontWeight = FontWeight.SemiBold)
}
internal fun timeOf(seconds: Double?) = seconds?.let {
    java.text.SimpleDateFormat("HH:mm:ss", java.util.Locale.ROOT).format(java.util.Date((it * 1000).toLong()))
}.orEmpty()
internal fun VibeSummary.priority() = when {
    approvals + reviews > 0 -> 1
    status == "failed" -> 2
    status in listOf("running","waiting","stopping") -> 3
    else -> 4
}
@Composable internal fun VStatus(status: String) {
    val (mark, k) = when (status) {
        "failed" -> "×" to "vibe.failed"
        "running","working","creating" -> "●" to "vibe.running"
        "waiting" -> "◆" to "vibe.approval"
        "review" -> "±" to "vibe.review"
        "proposed" -> "◇" to "vibe.proposed"
        "queued" -> "○" to "vibe.queued"
        "done" -> "✓" to "vibe.done"
        "stopped" -> "■" to "vibe.stopped"
        "stopping" -> "■" to "vibe.stopping"
        "applied" -> "✓" to "vibe.applied"
        "clean" -> "✓" to "vibe.clean"
        else -> return
    }
    val p = MaterialTheme.colorScheme
    Text("$mark ${t(k)}",fontSize = 12.sp, maxLines = 1, color = when (mark) {
        "×" -> p.error
        "✓","○" -> p.onSurfaceVariant
        else -> p.primary
    })
}
internal fun VibeMemory.openProject(id: String, project: String, conversation: String? = null) {
    go(Chat, switching = true)
    host = id
    warning = ""
    pending = command("snapshot", "project" to project, "conversation" to conversation.orEmpty(), "latest" to (conversation == null))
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
    val onHome = this.onHome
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
                if (id!=host && !onHome && id !in pendingDrafts && hosts[id]?.busy!=true) continue
                val selected = id==host && !onHome
                if (selected && model.appVisible.value) model.touchProbe(id)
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
        val medium = !wide && maxWidth >= 600.dp
        val triple = maxWidth >= 1200.dp
        val openingLog = m.openingLog
        val projectMode = openingLog == null && !m.onHome && m.screen !in listOf(Projects,Settings) && m.project != null
        val code = m.screen in listOf(Code,Diff)
        val compact = maxHeight < 420.dp
        val showNavigation = !compact || (projectMode && maxHeight >= 240.dp)
        val dock = triple && maxHeight >= 620.dp && projectMode && m.screen !in listOf(Terminal, Logs)
        val sideChat = wide && code
        val sideProjects = wide && (!code || triple) && m.screen !in listOf(Terminal,Logs,HomeLogs,Settings,Projects)
        Column(Modifier.fillMaxSize()) {
            if (!compact || !projectMode) Row(Modifier.fillMaxWidth().height(48.dp).background(MaterialTheme.colorScheme.surfaceContainer),
                verticalAlignment = Alignment.CenterVertically) {
                if (m.screen == Home) VAction("DGL · ${t("vibe.title")}", true) { m.go(Projects) }
                else VAction("‹", modifier = Modifier.semantics { contentDescription = t("vibe.previous") }) { m.back() }
                Column(Modifier.weight(1f).padding(start=6.dp)) {
                    val title = when (m.screen) {
                        Home -> t("vibe.home")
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
                    if (!m.onHome && openingLog == null) VLabel(listOfNotNull(m.project?.name, client?.host?.alias).joinToString(" · "))
                }
                if (m.screen !in listOf(Logs,HomeLogs)) VAction("⌕", modifier = Modifier.semantics { contentDescription = t("vibe.search") }) { m.search = !m.search; m.query = "" }
                VAction(t("vibe.manual")) { manual() }
            }
            if (m.search && m.screen !in listOf(Logs,HomeLogs)) OutlinedTextField(m.query, { m.query = it }, Modifier.fillMaxWidth(), singleLine = true,
                placeholder = { Text(t("vibe.search")) })
            if (s.busy || openingLog != null) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (openingLog != null) return@Column
            val error = m.warning.ifEmpty { if (m.onHome || s.error == t("vibe.offline")) "" else s.error }
            if (projectMode && !s.connected) VAction(t("vibe.offline"),true) { m.go(Projects) }
            if (error.isNotEmpty()) Text(error,Modifier.padding(horizontal = 8.dp),fontSize = 13.sp,color = MaterialTheme.colorScheme.error)
            Row(Modifier.weight(1f).fillMaxWidth()) {
                if (sideProjects) {
                    Column(Modifier.width(232.dp)) {
                        when (m.screen) {
                            Code -> m.FilesView()
                            Diff -> m.ChangeList()
                            else -> m.ProjectList(model, edit)
                        }
                    }
                    VerticalDivider()
                }
                Column(Modifier.weight(1f)) {
                    when (m.screen) {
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
                if (sideChat || (triple && m.screen == Chat)) {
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
            if (showNavigation && m.screen !in listOf(Terminal,HomeLogs)) {
                HorizontalDivider()
                if (projectMode) VStrip {
                    if (compact) VAction("‹", modifier = Modifier.semantics { contentDescription = t("vibe.previous") }) {
                        focus.clearFocus()
                        m.back()
                    }
                    for ((page,label) in listOf(Chat to "vibe.chat",Files to "vibe.files",Changes to "vibe.diff",
                        Logs to "vibe.logs", Terminal to "vibe.shell",Projects to "vibe.projects",Settings to "common.settings",Home to "vibe.home")) {
                        VAction(t(label), m.screen == page || (page == Logs && dock && m.logPanel)) {
                            when {
                                page == Projects && medium -> m.projectSheet = true
                                page == Logs && dock -> m.logPanel = !m.logPanel
                                else -> m.showScreen(page)
                            }
                        }
                    }
                    if (compact) VAction(t("vibe.manual")) { manual() }
                } else Row(Modifier.fillMaxWidth()) {
                    for ((page,label) in listOf(Home to "vibe.home",Projects to "vibe.projects",Tasks to "vibe.tasks",Settings to "common.settings")) {
                        VAction(t(label),m.screen==page,Modifier.weight(1f)) { m.go(page) }
                    }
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
        if (folders?.request != null) {
            m.ProjectFolderDialog(folders)
            return@let
        }
        AlertDialog(onDismissRequest = { m.prompt = null }, title = { Text(prompt.label) },
            text = { Column(Modifier.verticalScroll(rememberScrollState())) {
                if (prompt.context.isNotEmpty()) Text(prompt.context)
                if (prompt.hint.isNotEmpty()) OutlinedTextField(m.response, { m.response = it }, placeholder = { Text(prompt.hint) })
                if (folders != null) {
                    TextButton({ m.browseFolders(folders) }) { Text(t("vibe.pick_folder")) }
                    TextButton({ m.pickSession(folders) }) { Text(t("vibe.import_session")) }
                }
            } }, confirmButton = { TextButton({
                if (m.response.composition == null) {
                    if (folders == null) m.prompt = null
                    prompt.confirm(m.response.text)
                }
            }, enabled = prompt.hint.isEmpty() || m.response.text.isNotBlank()) { Text(prompt.label) } },
            dismissButton = { TextButton({ m.prompt = null }) { Text(t("common.cancel")) } })
    }
}

@Composable private fun VibeMemory.ProjectList(model: AppModel, edit: (HostProfile?) -> Unit) {
    val local by model.local.collectAsState()
    val state = overview
    val client = clients[host]
    val trust = client?.trustRequest?.collectAsState()?.value
    val status = client?.status?.collectAsState()?.value
    LazyColumn(Modifier.fillMaxSize()) {
        for (id in (local.preferences.vibeRecent.keys + hosts.keys).distinct()
            .filter { id -> id in clients || local.hosts.any { it.id == id } }) {
            val alias = local.hosts.find { it.id == id }?.alias ?: clients[id]?.host?.alias ?: id
            val live = hosts[id]?.projects.orEmpty().associateBy { it.id }
            val projects = local.preferences.vibeRecent[id].orEmpty().map {
                live[it.id]?.let { current -> RecentProject(current.id, current.name) } ?: it
            } + live.values.map { RecentProject(it.id,it.name) }
            for (p in projects.distinctBy { it.id }.filter { it.name.contains(query,true) }) {
                val selected = id == host && p.id == state.project
                item {
                    Column(Modifier.fillMaxWidth().heightIn(min=48.dp).clickable { openProject(id,p.id) }.padding(horizontal = 10.dp,vertical=4.dp)) {
                        Text((if (selected) "▾  " else "▸  ") + p.name,fontSize = 14.sp,maxLines = 1,overflow = TextOverflow.Ellipsis)
                        VLabel(alias,Modifier.padding(start=16.dp))
                    }
                }
                if (selected) {
                    items(state.conversations) { c ->
                        VAction((if (c.archived > 0) "◌  " else "   ") + c.name,c.id==state.conversation,Modifier.fillMaxWidth()) { openProject(id,p.id,c.id) }
                    }
                    item { VAction("＋ ${t("vibe.new")}") { openProject(id,p.id,"") } }
                }
            }
        }
        item { VHeading(t("common.hosts")) }
        items(local.hosts) { h ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                VAction(h.alias,h.id == host,Modifier.weight(1f)) {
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
        }
        item { VAction(t("host.add_short")) { edit(null) } }
        item {
            when {
                trust != null -> Column(Modifier.padding(8.dp)) {
                    Text(tr("workspace.first_connection_prompt",trust.endpoint,trust.fingerprint))
                    VAction(t("workspace.trust_after_verify"),true) { client.trust() }
                }
                host.isEmpty() -> Text(t("vibe.connect"),Modifier.padding(8.dp))
                !state.connected -> Column {
                    Text(status?.message?.ifBlank { null } ?: t("vibe.offline"))
                    VAction(t("workspace.retry_refresh")) {
                        if (client != null) client.retryNow() else refresh++
                    }
                }
                !state.installed -> VAction(t("vibe.install"),true) { confirm("vibe.install",command("install"),t("vibe.consent")) }
                else -> VAction(t("vibe.register"),true) { registerProject() }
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
    VStrip {
        VLabel("  ● ${rows.count { it.third.status == "running" }}   ◇ ${rows.count { it.third.status == "waiting" }}   ◆ ${rows.sumOf { it.third.approvals }}   ",accent=true)
        VAction(t(labels[filter])) { filter = (filter + 1) % labels.size }
        VAction(t("vibe.sort"),sort) { sort = !sort }
        VAction("↻",modifier = Modifier.semantics { contentDescription = t("vibe.refresh") }) { refresh++ }
    }
    LazyColumn(Modifier.fillMaxSize()) {
        for (i in 1..4) {
            val group = rows.filter { it.third.priority() == i }
            if (group.isEmpty() || (filter != 0 && filter != i)) continue
            item { VHeading("${t(labels[i])}   ${group.size}") }
            items(if (sort) group.sortedBy { it.second } else group.sortedByDescending { it.third.time }) { (id,name,r) ->
                Row(Modifier.fillMaxWidth().heightIn(min=48.dp).clickable { openProject(id,r.project,r.conversation) }
                    .padding(horizontal = 10.dp,vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(r.name,fontSize = 14.sp,maxLines = 1,overflow = TextOverflow.Ellipsis)
                        VLabel("$name · ${r.agent}  ${timeOf(r.time)}")
                    }
                    VStatus(if(r.approvals>0) "waiting" else if(r.reviews>0) "review" else r.status)
                    VLabel("   ${r.done}/${r.total}")
                }
                HorizontalDivider()
            }
        }
    }
}
