package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.t
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.coroutines.launch
import kotlinx.serialization.json.*

internal data class LogFilter(
    val query: String = "",
    val project: String = "",
    val agent: String = "",
    val task: String = "",
    val kind: String = "",
) {
    fun accepts(row: HomeLogRow, tab: Int): Boolean {
        val e = row.event
        return (tab != 1 || e.kind in listOf("failed", "error", "conflict")) && (tab != 2 || e.kind != "tool") &&
            (project.isEmpty() || project == "${row.host}:${e.project}") &&
            (agent.isEmpty() || agent == e.agent) &&
            (task.isEmpty() || task == "${row.host}:${e.task}") &&
            (kind.isEmpty() || kind == e.kind)
    }

    fun matches(row: HomeLogRow, tab: Int) = accepts(row, tab) &&
        (query.isBlank() || row.event.body.contains(query.trim(), ignoreCase = true))
}

// Owned by VibeMemory only. Each conversation and the combined home list have their own anchor.
internal class LogState {
    val list = LazyListState()
    var filter by mutableStateOf(LogFilter())
    // A historical task can be filtered even when it no longer has a detail row.
    var linkedTask by mutableStateOf(false)
    val task get() = if (linkedTask) filter.task.substringAfterLast(':') else ""
    var filtering by mutableStateOf(false)
    var tab by mutableIntStateOf(0)
    var detail by mutableStateOf<String?>(null)
    private var keys = emptyList<String>()
    private var lastFilter = LogFilter()
    private var lastTab = 0

    // Keep a stable anchor even when a burst inserts more items than the
    // LazyColumn's nearby key cache covers, or while this list is off screen.
    fun updateAnchor(next: List<String>) {
        val reset = lastFilter != filter || lastTab != tab
        if (!reset && keys == next) return
        val index = list.firstVisibleItemIndex
        val offset = list.firstVisibleItemScrollOffset
        val previous = keys.getOrNull(index)
        val target = if (reset || previous == null || (index == 0 && offset == 0)) -1 else next.indexOf(previous)
        if (target < 0) list.requestScrollToItem(0)
        else if (target != index) list.requestScrollToItem(target, offset)
        keys = next
        lastFilter = filter
        lastTab = tab
    }

    fun bodyRequests(rows: List<HomeLogRow>): Map<String, List<Long>> =
        rows.asSequence().filter { it.event.truncated && (if (detail != null) it.key == detail
            else filter.query.isNotBlank() && filter.accepts(it, tab)) }
            .groupBy({ it.host }, { it.event.seq }).mapValues { it.value.take(120) }
}

internal fun VibeHostOverview.homeRead(seqs: List<Long>?): JsonObject? {
    if (!connected || busy || homeLoading) return null
    if (seqs == null) return if (homeOlder) command("homeOlder") else null
    // A polling result can arrive between composition and the effect's execution.
    val missing = homeEvents.asSequence().filter { it.truncated }.map { it.seq }.toHashSet()
    val needed = seqs.filter { it in missing }.take(120)
    if (needed.isEmpty()) return null
    return command("homeBody", "seqs" to JsonArray(needed.map(::JsonPrimitive)))
}

private fun VibeMemory.readHome(id: String, expected: VibeHostOverview?, seqs: List<Long>? = null) {
    val state = hosts[id] ?: return
    if (!onHome || state !== expected) return
    val request = state.homeRead(seqs) ?: return
    val client = source(id) ?: return
    val queued = runCatching { client.vibeRequest(state.version, request.toString()) }.getOrNull() != null
    hosts[id] = state.copy(homeLoading = queued, homeError = if (queued) "" else t("vibe.stale"))
}

@Composable private fun LogChoice(label: String, selected: String, options: Map<String, String>, choose: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        val name = if (selected.isEmpty()) t("vibe.all") else options[selected] ?: selected.substringAfter(':')
        VAction("$label · $name ▾", selected.isNotEmpty(), Modifier.fillMaxWidth()) { open = true }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            DropdownMenuItem(text = { Text(t("vibe.all")) }, onClick = { choose(""); open = false })
            for ((key, value) in options.entries.sortedBy { it.value }) {
                DropdownMenuItem(text = { Text(value) }, onClick = { choose(key); open = false })
            }
        }
    }
}

private fun VibeMemory.logRows() = if (onHome) homeLogRows() else overview.events.asReversed().map {
    HomeLogRow(host, "", it.copy(project = overview.project, conversation = overview.conversation))
}

// Keep the dialog mounted while the IME temporarily hides the docked log panel.
@Composable internal fun VibeMemory.LogFilters() {
    val state = logState
    if (!state.filtering) return
    val rows = logRows()
    fun close() { state.filtering = false }
    var draft by remember(state) { mutableStateOf(state.filter) }
    val projects = rows.associate {
        val name = hosts[it.host]?.projects?.find { p -> p.id == it.event.project }?.name ?: it.event.project
        "${it.host}:${it.event.project}" to "${clients[it.host]?.host?.alias ?: it.host} · $name"
    }
    val tasks = rows.filter { it.event.task.isNotEmpty() }.associate {
        "${it.host}:${it.event.task}" to (if (onHome) "${clients[it.host]?.host?.alias ?: it.host} · " else "") + it.event.task
    }
    AlertDialog(onDismissRequest = ::close, title = { Text(t("vibe.filter")) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            OutlinedTextField(draft.query, { draft = draft.copy(query = it) }, singleLine = true,
                label = { Text(t("vibe.log_body")) })
            LogChoice(t("vibe.project"), draft.project, projects) { draft = draft.copy(project = it) }
            LogChoice(t("vibe.agent"), draft.agent, rows.map { it.event.agent }.filter { it.isNotEmpty() }.associateWith { it }) {
                draft = draft.copy(agent = it)
            }
            LogChoice(t("vibe.log_task"), draft.task, tasks) { draft = draft.copy(task = it) }
            LogChoice(t("vibe.log_kind"), draft.kind, rows.associate { it.event.kind to it.event.kind }) {
                draft = draft.copy(kind = it)
            }
            VAction(t("vibe.log_reset")) { draft = LogFilter() }
        }
    }, confirmButton = { VAction(t("common.ok"), true) { applyLogFilter(draft); close() } },
        dismissButton = { VAction(t("common.cancel")) { close() } })
}

// Bound each text layout even for a tool output containing thousands of newlines.
internal fun logBlocks(body: String): List<String> = buildList {
    var start = 0
    while (start < body.length) {
        var end = minOf(start + 2048, body.length)
        if (end < body.length) {
            val newline = body.substring(start, end).lastIndexOf('\n')
            if (newline >= 0) end = start + newline + 1
            else if (body[end - 1].isHighSurrogate()) end--
        }
        add(body.substring(start, end))
        start = end
    }
}

internal fun VibeHostOverview.logTiming(event: VibeEvent): List<VibeTimeLine> {
    val timing = runTiming ?: return emptyList()
    if (event.kind == "user" && timing.userSeq == event.seq) return listOf(timing.summary)
    val lines = timing.tasks[event.task] ?: return emptyList()
    val task = tasks.find { it.id == event.task } ?: return emptyList()
    val name = listOf(task.spec.role, task.profile.profile()).filter(String::isNotEmpty).joinToString("  ·  ")
    return if (name.isEmpty()) lines else listOf(VibeTimeLine(name)) + lines
}

@Suppress("DEPRECATION")
@Composable private fun LogDetail(row: HomeLogRow?, timing: List<VibeTimeLine>, error: String, retry: () -> Unit, close: () -> Unit) {
    val clipboard = LocalClipboardManager.current
    val body = row?.event?.takeUnless { it.truncated }?.body
    AlertDialog(onDismissRequest = close, title = { Text(t("vibe.log_full")) }, text = {
        when {
            row == null -> Text(t("vibe.stale"))
            body != null -> {
                val blocks = remember(body) { logBlocks(body) }
                LazyColumn {
                    if (timing.isNotEmpty()) item { TimingLines(timing); HorizontalDivider() }
                    items(blocks) { block ->
                        SelectionContainer {
                            Text(block.removeSuffix("\n"), fontFamily = FontFamily.Monospace,
                                fontSize = 13.sp, lineHeight = 18.sp)
                        }
                    }
                }
            }
            error.isNotEmpty() -> Column { Text(error); VAction(t("vibe.log_retry"), click = retry) }
            else -> Text(t("vibe.log_loading"))
        }
    }, confirmButton = {
        if (body != null) VAction(t("vibe.copy"), true) { clipboard.setText(AnnotatedString(body)) }
    }, dismissButton = { VAction(t("common.close"), click = close) })
}

@Composable internal fun VibeMemory.LogView(docked: Boolean = false) {
    val home = onHome
    val state = logState
    val list = state.list
    val scope = rememberCoroutineScope()
    val rows = logRows()
    val matches = rows.filter { state.filter.matches(it, state.tab) }
    val sources = if (home) hosts.filter { (id, s) ->
        s.connected && (state.filter.project.isEmpty() || state.filter.project.startsWith("$id:"))
    } else emptyMap()
    val requests = if (home) state.bodyRequests(rows) else emptyMap()
    fun fetch(id: String) = readHome(id, sources[id], requests[id] ?: emptyList())
    LaunchedEffect(state, requests, sources) {
        for (id in requests.keys) if (hosts[id]?.homeError.isNullOrEmpty()) fetch(id)
    }
    SideEffect { state.updateAnchor(matches.map { it.key }) }
    if (state.detail != null) {
        val row = rows.find { it.key == state.detail }
        val timing = if (home || row == null) emptyList() else overview.logTiming(row.event)
        LogDetail(row, timing, hosts[row?.host]?.homeError.orEmpty(), { if (row != null) fetch(row.host) }) { state.detail = null }
    }
    val active = state.filter != LogFilter()
    val loading = sources.values.any { it.homeLoading }
    val failed = sources.filterValues { it.homeError.isNotEmpty() }
    val earlier = sources.filterValues { it.homeOlder }
    @Composable fun controls() {
        VAction(t("vibe.filter"), active) { state.filtering = true }
        if (active) VAction(t("vibe.log_reset")) { applyLogFilter(LogFilter()) }
        VAction(t("vibe.log_latest")) { scope.launch { list.scrollToItem(0) } }
        if (loading) VLabel(t("vibe.log_loading"))
        else if (failed.isNotEmpty()) VAction(t("vibe.log_retry")) {
            for ((id, source) in failed) {
                if (id in requests) fetch(id)
                else if (source.homeOlder) readHome(id, source)
                else hosts[id] = source.copy(homeError = "")
            }
        }
        if (!loading && (if (home) earlier.isNotEmpty() else overview.older && !overview.busy)) {
            VAction(t("vibe.more")) {
                if (home) earlier.forEach { (id, source) -> readHome(id, source) }
                else submit(command("older"))
            }
        }
    }
    if (!docked) VStrip {
        listOf("vibe.logs","vibe.problems","vibe.history").forEachIndexed { i, label ->
            VTab(t(label), state.tab == i) { state.tab = i }
        }
    }
    VStrip { controls() }
    LazyColumn(Modifier.fillMaxSize(), state = list) {
        if (matches.isEmpty() && !loading) item { Text(t("vibe.logs_empty"), Modifier.padding(12.dp), fontSize = 14.sp) }
        items(matches, key = { it.key }) { row ->
            val e = row.event
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).heightIn(min=48.dp).clickable(role = Role.Button) {
                    if (home) openHomeLog(row) else state.detail = row.key
                }.padding(horizontal=12.dp, vertical=6.dp)) {
                    if (home) Text(row.source, fontSize=14.sp, fontWeight=FontWeight.SemiBold, maxLines=2, overflow=TextOverflow.Ellipsis)
                    VLabel(listOf(timeOf(e.time), e.agent, e.kind, e.task.take(6)).filter(String::isNotEmpty).joinToString("  "), accent=true)
                    Text(e.body.take(240), fontFamily=FontFamily.Monospace, fontSize=12.sp,
                        lineHeight=17.sp, maxLines=2, overflow=TextOverflow.Ellipsis)
                }
                VAction(t("vibe.log_full"), modifier = Modifier.padding(end = VibeInset)) { state.detail = row.key }
            }
            HorizontalDivider()
        }
    }
}
