package kim.jujin.dglc.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kotlinx.serialization.json.*

internal enum class VibeScreen { Home, HomeLogs, Projects, Chat, Tasks, Files, Code, Changes, Diff, Logs, Terminal, Settings, Models, Approval }

internal class VibeBuffer(base: VibeDocument) {
    var base by mutableStateOf(base)
    val vertical = ScrollState(0)
    val horizontal = ScrollState(0)
    var lastCursor: androidx.compose.ui.text.TextRange? = null
    val editor = TextFileEditor(base.file, base.text)
    var editing by mutableStateOf(false)
    var latest by mutableStateOf<VibeDocument?>(null)
    var saving: String? = null
    var compare by mutableStateOf(false)
}

internal fun command(op: String, vararg params: Pair<String, Any?>) = buildJsonObject {
    put("op", op)
    for ((key, value) in params) when (value) {
        is Boolean -> put(key, value)
        is Number -> put(key, value)
        is JsonElement -> put(key, value)
        is String -> put(key, value)
    }
}

internal fun JsonElement?.getField(key: String) = (this as? JsonObject)?.get(key)
internal fun JsonElement?.str(key: String) = (getField(key) as? JsonPrimitive)?.contentOrNull.orEmpty()
internal fun JsonElement?.profile() = listOf("agent","model","effort").map(::str).filter(String::isNotEmpty).joinToString(" · ")
internal data class VibePrompt(val label: String, val hint: String, val context: String, val confirm: (String) -> Unit,
                              val folders: ProjectFolders? = null, val sessions: SessionImport? = null,
                              val hooks: HookReview? = null)
internal data class VibePlace(
    val screen: VibeScreen,
    val host: String,
    val project: String,
    val conversation: String,
    val file: String?,
)
internal data class PendingDraft(val id: String, val key: String, val value: String?, val initial: JsonObject? = null)
internal data class HomeLogRow(val host: String, val source: String, val event: VibeEvent) {
    val key get() = "$host:${event.seq}"
}

// One owner per AppModel. Neither the Android saved-state registry nor LocalState owns these buffers.
internal class VibeMemory(geometry: kim.jujin.dglc.storage.WorkspaceRepository? = null,
                          private val live: (ClientConnection) -> Boolean = { true }) {
    val tabs = VibeTabs(geometry)
    private var selecting by mutableStateOf<String?>(null)
    val loadingPage get() = pending != null || selecting != null ||
        (tabs.wide && screen in listOf(VibeScreen.Chat, VibeScreen.Code, VibeScreen.Files, VibeScreen.Changes,
            VibeScreen.Diff, VibeScreen.Tasks, VibeScreen.Logs) &&
            tabs.selected?.let { it.host != host || !it.matches(overview) } == true)
    var screen by mutableStateOf(VibeScreen.Home)
    val onHome get() = screen == VibeScreen.Home || screen == VibeScreen.HomeLogs
    private val history = mutableListOf<VibePlace>()
    val hosts = mutableStateMapOf<String, VibeHostOverview>()
    val clients = mutableStateMapOf<String, ClientConnection>()
    private val generations = mutableMapOf<String, Long>()

    // Prefer a tab as soon as one exists, even during the probe's last expiry tick.
    fun sources(tabs: List<ClientConnection>, probes: Map<String, HostProbe>): Map<String, ClientConnection> {
        val sources = tabs.groupBy { it.host.id }.mapValuesTo(mutableMapOf()) { (id, group) ->
            group.find { it === clients[id] } ?: group.first()
        }
        for ((id, probe) in probes) if (probe.live) sources.putIfAbsent(id, probe.client)
        return sources
    }

    fun source(id: String) = clients[id]?.takeIf { it.generation == generations[id] && live(it) }

    fun unbind(id: String) {
        if (prompt?.sessions?.client?.host?.id == id) {
            prompt = null
            warning = t("vibe.session_error")
        }
        if (id == host) selecting = null
        clients.remove(id)
        generations.remove(id)
        val old = hosts[id] ?: return
        val error = t(if (old.busy) "vibe.uncertain" else "vibe.offline")
        accept(id, old.copy(version = 0, connected = false, busy = false, ack = "", error = error,
            references = null, folders = null, homeLoading = false, detail = null))
    }

    fun bind(client: ClientConnection) {
        val id = client.host.id
        val generation = client.generation
        if (clients[id] === client && generations[id] == generation) return
        if (id in clients) unbind(id)
        if (id == host && !onHome && pending == null) {
            // The visible page may have changed while the previous connection was busy.
            // Only restore selection. A lost mutation is never queued on a new connection.
            val page = tabs.selected?.takeIf { tabs.wide && it.host == id && it.screen == screen }
            if (page != null) pending = page.selection()
            else if (overview.project.isNotEmpty())
                pending = command("snapshot", "project" to overview.project, "conversation" to overview.conversation)
        }
        clients[id] = client
        generations[id] = generation
    }

    fun receive(client: ClientConnection, before: VibeHostOverview?, state: VibeHostOverview): Boolean {
        val id = client.host.id
        // A request or tab close can occur while the poll is decoded off the UI thread.
        if (source(id) !== client || hosts[id] !== before) return false
        accept(id, state)
        return true
    }
    var host by mutableStateOf("")
    var pending by mutableStateOf<JsonObject?>(null)
    var openingLog by mutableStateOf<HomeLogRow?>(null)
        private set
    private var logReceipt: String? = null
    var warning by mutableStateOf("")
    val overview get() = hosts[host] ?: VibeHostOverview()
    val project get() = overview.projects.find { it.id == overview.project }
    val chat get() = overview.conversations.find { it.id == overview.conversation }
    val scope get() = "$host:${overview.project}"
    val key get() = "$scope:${overview.conversation}"
    val drafts = mutableStateMapOf<String, TextFieldValue>()
    var reference by mutableStateOf<ReferenceSearch?>(null)
    val pendingDrafts = mutableMapOf<String, PendingDraft>()
    // Only explicit overrides travel with the first send. Empty fields keep tracking
    // the project's defaults, even while another device edits those defaults.
    private val overrides = mutableStateMapOf<String, JsonObject>()
    val initialOptions get() = if (overview.conversation.isEmpty()) overrides[key] else null
    val composerProfile get() = (chat?.profile as? JsonObject ?: initialOptions?.get("profile")
        ?: project?.settings.getField("main")).profile()
    val orchestrating get() = chat?.let { it.orchestrate == 1 }
        ?: ((initialOptions?.get("orchestrate") ?: project?.settings.getField("orchestrate")) == JsonPrimitive(true))

    private fun setInitialOption(name: String, value: JsonElement) {
        if (project == null || pending != null || overview.conversation.isNotEmpty()) return
        overrides[key] = JsonObject(initialOptions.orEmpty() + (name to value))
    }
    fun toggleOrchestration() {
        if (overview.conversation.isEmpty()) setInitialOption("orchestrate", JsonPrimitive(!orchestrating))
        else submit(command("orchestrate"))
    }
    fun chooseProfile(profile: JsonObject) {
        if (picker == "chat" && overview.conversation.isEmpty()) {
            setInitialOption("profile", profile)
            return
        }
        val request = modelRequest(profile) ?: run { warning = t("vibe.stale"); return }
        if (picker == "add") confirm("vibe.add_role", request, hint = t("vibe.role")) else submit(request)
    }
    val documents = mutableStateMapOf<Pair<String,String>, VibeBuffer>()
    val active = mutableStateMapOf<String,String>()
    val trees = mutableStateMapOf<String,VibeDetail>()
    val changes = mutableStateMapOf<String,VibeDetail>()
    val diffs = mutableStateMapOf<String,VibeDetail>()
    val comments = mutableStateMapOf<String,List<VibeReviewComment>>()
    val lists = mutableMapOf<String,LazyListState>()
    private val tools = mutableStateMapOf<Pair<String, Long>, Boolean>()
    fun toolExpanded(seq: Long) = tools[key to seq] == true
    fun toggleTool(seq: Long) {
        val item = key to seq
        if (tools.remove(item) == null) tools[item] = true
    }
    val terminals = mutableStateMapOf<String, List<ClientConnection>>()
    var terminal by mutableStateOf<ClientConnection?>(null)
    fun attachTerminal(target: String, tab: ClientConnection) {
        for ((key, previous) in terminals.toMap()) if (tab in previous) {
            if (previous.size == 1) terminals.remove(key) else terminals[key] = previous - tab
        }
        terminals[target] = terminals[target].orEmpty() + tab
        if (target == scope) terminal = tab
    }
    fun currentTerminal(tabs: List<ClientConnection>): ClientConnection? {
        val attached = terminals[scope].orEmpty().filter { it in tabs }
        return terminal?.takeIf { it in attached } ?: attached.lastOrNull()
    }
    var projectSheet by mutableStateOf(false)
    var logPanel by mutableStateOf(true)
    var homeLogPanel by mutableStateOf(false)
    private val logs = mutableMapOf<String, LogState>()
    val logState get() = logs.getOrPut(if (onHome) "home" else key) { LogState() }
    var prompt by mutableStateOf<VibePrompt?>(null)
    var response by mutableStateOf(TextFieldValue())
    var query by mutableStateOf("")
    var search by mutableStateOf(false)
    var picker by mutableStateOf("")
    val task get() = if (onHome || pending != null) "" else logState.task
    private var assignment by mutableStateOf<VibeApproval?>(null)
    val selectedTask get() = overview.tasks.find { it.id == task }
    val planApproval get() = overview.approvals.singleOrNull { it.kind == "plan" || it.kind == "limit" }
    val staleAssignment get() = picker.startsWith("task:") &&
        (assignment == null || assignment != planApproval || overview.status != "waiting" ||
            picker != "task:$task" || selectedTask?.status != "proposed")

    fun pickTaskModel() {
        if (selectedTask?.status != "proposed") return
        assignment = planApproval ?: return
        picker = "task:$task"
        go(VibeScreen.Models)
    }

    fun modelRequest(profile: JsonObject): JsonObject? {
        if (staleAssignment) return null
        val ticket = assignment.takeIf { picker.startsWith("task:") }
        return command("model", "picker" to picker, "profile" to profile,
            "approval" to ticket?.id, "revision" to ticket?.revision)
    }

    fun selectTask(id: String, send: (JsonObject) -> String? = { submit(it) }): Boolean {
        if (onHome || (id.isNotEmpty() && overview.tasks.none { it.id == id })) return false
        if (id.isNotEmpty() && send(command("task", "task" to id)) == null) return false
        if (id.isEmpty() && task.isNotEmpty() && overview.connected && !overview.busy) {
            send(command("task", "task" to ""))
        }
        logState.detail = null
        logState.filter = logState.filter.copy(task = if (id.isEmpty()) "" else "$host:$id")
        logState.linkedTask = id.isNotEmpty()
        return true
    }

    fun applyLogFilter(filter: LogFilter) {
        if (!onHome && filter.task != logState.filter.task) {
            val id = overview.tasks.find { "$host:${it.id}" == filter.task }?.id.orEmpty()
            if (!selectTask(id)) return
        }
        logState.filter = filter
    }

    var split by mutableStateOf(false)
    var refresh by mutableIntStateOf(0)
    val current get() = documents[scope to active[scope]]
    val dirty get() = documents.values.any { it.editor.dirty }

    fun homeLogRows(): List<HomeLogRow> = hosts.flatMap { (id, state) ->
        if (!state.connected) return@flatMap emptyList()
        val alias = clients[id]?.host?.alias ?: id
        val projects = state.projects.associateBy { it.id }
        val seen = mutableSetOf<Long>()
        state.homeEvents.mapNotNull { event ->
            if (event.project.isEmpty() || event.conversation.isEmpty() || !seen.add(event.seq)) return@mapNotNull null
            val project = projects[event.project] ?: return@mapNotNull null
            val name = event.conversationName.ifEmpty { event.conversation }
            HomeLogRow(id, "$alias · ${project.name} · $name", event)
        }
    }.sortedWith(compareByDescending<HomeLogRow> { it.event.time }.thenBy { it.host }.thenByDescending { it.event.seq })

    fun openHomeLog(row: HomeLogRow) {
        val state = hosts[row.host] ?: return
        val event = row.event
        if (!onHome || !state.connected || state.homeEvents.none {
            it.seq == event.seq && it.project == event.project && it.conversation == event.conversation
        }) return
        query = ""
        search = false
        openProject(row.host, event.project, event.conversation)
        openingLog = row
    }

    fun submitSelection() {
        val request = pending ?: return
        pending = null
        if (!overview.installed) {
            go(VibeScreen.Projects)
            return
        }
        val receipt = submit(request)
        if (tabs.wide) selecting = receipt
        if (openingLog != null) {
            logReceipt = receipt
            if (receipt == null) {
                back()
                warning = t("vibe.stale")
            }
        }
    }

    fun go(to: VibeScreen, switching: Boolean = false) {
        if (switching || screen != to) reference = null
        openingLog = null
        projectSheet = false
        if (to == VibeScreen.Home) {
            history.clear()
            pending = null
            warning = ""
        } else if (screen != to || switching) {
            history.add(VibePlace(screen, host, overview.project, overview.conversation, active[scope]))
        }
        screen = to
        if (to == VibeScreen.Home || switching) selecting = null
        if (!switching) tabs.show(this)
    }

    fun activatePage(page: VibeTab?) {
        reference = null
        openingLog = null
        projectSheet = false
        warning = ""
        search = false
        query = ""
        selecting = null
        pending = null
        if (page == null || page.screen == VibeScreen.Home) {
            screen = VibeScreen.Home
            return
        }
        val wasHome = onHome
        host = page.host
        screen = page.screen
        if (wasHome || !page.matches(overview) || !overview.connected || overview.busy) {
            pending = page.selection()
        }
        refresh++
    }

    fun back() {
        reference = null
        openingLog = null
        selecting = null
        val place = history.removeLastOrNull()
        pending = null
        warning = ""
        if (place == null || place.screen == VibeScreen.Home) {
            go(VibeScreen.Home)
            return
        }
        if (place.screen == VibeScreen.HomeLogs) {
            screen = place.screen
            return
        }
        host = place.host
        if (place.project.isNotEmpty()) {
            place.file?.let { active["$host:${place.project}"] = it }
            if (overview.project != place.project || overview.conversation != place.conversation) {
                pending = command("snapshot", "project" to place.project, "conversation" to place.conversation)
            }
        }
        screen = place.screen
        tabs.show(this)
    }
    fun ask(label: String, hint: String = "", context: String = "", confirm: (String) -> Unit) {
        response = TextFieldValue()
        prompt = VibePrompt(label, hint, context, confirm)
    }
    fun submit(q: JsonObject, expected: Long = overview.version): String? {
        if (!overview.connected || overview.busy || pending != null || expected != overview.version ||
            (q.str("op") != "snapshot" && loadingPage)) {
            warning=t("vibe.stale");return null
        }
        val client = source(host)
        val sending = q.str("op") == "send"
        val initial = if (sending) initialOptions else null
        val request = if (initial != null) JsonObject(q + ("initial" to initial)) else q
        val id = runCatching { client?.vibeRequest(expected, request.toString()) }.getOrNull()
        warning = if (id == null) t("vibe.stale") else ""
        if (id != null) {
            if (sending) {
                // A submodule prompt sends its own message and never consumes composer text.
                val text = q.str("text").takeUnless { "target" in q }
                pendingDrafts[host] = PendingDraft(id, key, text, initial)
            }
            // Lock controls before the next frame can deliver another click.
            hosts[host] = overview.copy(busy = true, busyAgent = q.str("agent"))
            refresh++
        }
        return id
    }
    fun confirm(label: String, q: JsonObject, context: String = "", hint: String = "", hooks: HookReview? = null) {
        val version = overview.version
        val selected = host
        val client = source(host)
        val generation = client?.generation
        ask(t(label), hint, context) { value ->
            if (host != selected || client == null || source(host) !== client || client.generation != generation) {
                warning = t("vibe.stale")
                return@ask
            }
            submit(buildJsonObject {
                q.forEach { (k,v) -> put(k,v) }; put("confirmed", true)
                hooks?.detailChoice?.let { put("detailed", it) }
                if (hint.isNotEmpty()) put("text", value)
            }, version)
        }
        if (hooks != null) prompt = prompt?.copy(hooks = hooks)
    }
    fun send() {
        val draft = drafts[key] ?: return
        if (draft.composition != null || draft.text.isBlank()) return
        submit(command("send","text" to draft.text))
    }
    fun attach(value: String): Boolean {
        val old = drafts[key] ?: TextFieldValue()
        if (pending != null || old.composition != null) return false
        reference = null
        drafts[key] = old.insertDraft(value)
        go(VibeScreen.Chat)
        return true
    }
    fun save(buffer: VibeBuffer) {
        if (current !== buffer || !buffer.editing || buffer.latest != null || buffer.editor.value.composition != null) return
        val text = buffer.editor.beginSave() ?: return
        val doc = buffer.base
        buffer.saving = submit(command("save","name" to doc.file,"revision" to doc.revision,"text" to text,
            "newline" to doc.newline,"bom" to doc.bom))
        if (buffer.saving == null) buffer.editor.finishSave(t("vibe.stale"))
    }
    fun openFile(name: String) {
        if (documents.containsKey(scope to name)) { active[scope] = name; go(VibeScreen.Code) }
        submit(command("file", "name" to name))
    }
    fun accept(id: String, state: VibeHostOverview) {
        val previous = hosts.put(id, state)
        if (previous != null && (previous.project != state.project || previous.conversation != state.conversation))
            tabs.remember(id, previous)
        if (id == host && !state.busy && pending == null) {
            val target = selecting
            selecting = null
            if (state.connected && (target == null || state.ack == target) &&
                screen !in listOf(VibeScreen.Home, VibeScreen.HomeLogs, VibeScreen.Projects) && prompt?.sessions == null &&
                (target != null || pendingDrafts[id]?.id == state.ack || previous?.conversation != state.conversation))
                tabs.resolved(id, state)
        }
        if (id == host && prompt?.folders != null && (!state.connected || !state.installed)) prompt = null
        // Don't expose the previous conversation while an explicit event target is loading.
        val target = openingLog
        if (target != null && target.host == id && (!state.connected || (pending == null && !state.busy))) {
            openingLog = null
            if (!state.connected || state.ack != logReceipt || target.event.project != state.project ||
                target.event.conversation != state.conversation) {
                back()
                warning = state.error.ifEmpty { t("vibe.stale") }
            }
        }
        val projectKey = "$id:${state.project}"
        val chatKey = "$projectKey:${state.conversation}"
        if (!state.busy) logs[chatKey]?.let { log ->
            if (log.linkedTask && state.tasks.none { it.id == log.task }) {
                log.filter = log.filter.copy(task = "")
                log.linkedTask = false
                log.detail = null
                lists.remove("tasks:$chatKey")
            }
        }
        if (id == host && (!state.connected || !state.installed || reference?.key != chatKey)) reference = null
        if (!state.busy) {
            pendingDrafts.remove(id)?.let { sent ->
                if (state.connected && sent.id == state.ack) tabs.sent(sent.key, state.conversation)
                val draft = drafts[sent.key]
                if (state.connected && sent.id == state.ack && draft?.text.orEmpty() == sent.value.orEmpty() && draft?.composition == null) {
                    if (sent.value != null) {
                        drafts.remove(sent.key)
                        if (reference?.key == sent.key) reference = null
                    }
                    if (overrides[sent.key] == sent.initial) overrides.remove(sent.key)
                }
            }
            documents.filterKeys { it.first.startsWith("$id:") }.forEach { (key, b) ->
                val doc = state.detail?.document
                if (b.saving != null && (!state.connected || b.saving != state.ack || key.first != projectKey ||
                        doc == null || doc.file != key.second || doc.text != b.editor.value.text)) {
                    b.editor.finishSave(state.error.ifEmpty { t("vibe.uncertain") })
                    b.saving = null
                }
            }
        }
        val detail = state.detail ?: return
        if (state.busy || (detail == previous?.detail && previous.ack == state.ack && previous.project == state.project)) return
        if (detail.folder.isNotEmpty()) trees[projectKey] = detail
        if (detail.git || detail.modules.isNotEmpty()) {
            changes[chatKey] = detail
            if (detail.file.isEmpty()) {
                diffs.remove(chatKey)
                if (host == id && screen == VibeScreen.Diff) go(VibeScreen.Changes)
            }
        }
        if (detail.file.isNotEmpty()) diffs[chatKey] = detail
        val doc = detail.document ?: return
        val k = projectKey to doc.file
        val old = documents[k]
        when {
            old != null && old.saving == state.ack && old.editor.value.text == doc.text -> {
                old.editor.finishSave(null)
                old.base = doc
                old.saving = null
                old.latest = null
                old.compare = false
                old.editing = false
                // A slow acknowledgement must not reopen this tab over another document.
                return
            }
            old?.base?.revision == doc.revision -> return
            old != null && (old.editing || old.editor.dirty) -> { old.latest = doc; return }
            else -> documents[k] = VibeBuffer(doc)
        }
        active[projectKey] = doc.file
        if (id == host && screen == VibeScreen.Files) go(VibeScreen.Code)
    }
}
