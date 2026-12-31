package kim.jujin.dglc.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kotlinx.serialization.json.*

internal enum class VibeScreen { Home, HomeLogs, Projects, Chat, Tasks, Files, Code, Changes, Diff, Logs, Terminal, Settings, Models, Approval, Usage, Team }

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

internal data class VibePreview(val host: String, val scope: String, val path: String)

private val fullPath = Regex("^(/|~/|file:|[A-Za-z]:[/\\\\])")
private val imageName = Regex("(?i)\\.(png|jpe?g|webp|gif)$")

/** What to read for a file that the text editor cannot show, as `preview_link` in the core. */
internal fun previewLink(root: String, link: String): String? = when {
    fullPath.containsMatchIn(link) -> link
    imageName.containsMatchIn(link) -> "${root.trimEnd('/', '\\')}/$link"
    else -> null
}

/** A late click cannot start work or change the archived chat's composer. Project settings stay independent. */
private fun JsonObject.blockedWhileArchived() = when (str("op")) {
    "send", "aside", "restart", "decide", "revise", "assign", "orchestrate" -> true
    "model" -> str("picker") == "chat" || str("picker").startsWith("task:")
    else -> false
}

internal fun JsonElement?.getField(key: String) = (this as? JsonObject)?.get(key)
internal fun JsonElement?.str(key: String) = (getField(key) as? JsonPrimitive)?.contentOrNull.orEmpty()
internal fun JsonElement?.profile() = listOf("agent","model","effort").map(::str).filter(String::isNotEmpty).joinToString(" · ")
internal data class VibePrompt(val label: String, val hint: String, val context: String, val confirm: (String) -> Unit,
                              val folders: ProjectFolders? = null, val sessions: SessionImport? = null,
                              val hooks: HookReview? = null, val question: QuestionKey? = null,
                              val action: String = label, val roleError: ((String) -> String?)? = null)

private fun roleInputError(op: String, name: String, roles: JsonElement?, value: String): String? {
    val text = value.trim()
    val length = text.codePointCount(0, text.length)
    val control = text.any(Char::isISOControl)
    return when {
        op == "rolePrompt" -> if (length > 256 || control) t("vibe.role_prompt_hint") else null
        length !in 1..48 || control -> t("vibe.role_invalid")
        name != text && roles.getField(text) != null -> t("vibe.role_duplicate")
        else -> null
    }
}
internal data class VibePlace(
    val screen: VibeScreen,
    val host: String,
    val project: String,
    val conversation: String,
    val file: String?,
) {
    val onHome get() = screen == VibeScreen.Home || screen == VibeScreen.HomeLogs
}
/** The keyboard may still be composing a sent word. Retyping the same word starts a new draft. */
internal data class PendingDraft(val id: String, val key: String, val value: String?, val initial: JsonObject? = null,
                                 val plan: Boolean = false, val consumePlan: Boolean = plan,
                                 val composition: TextRange? = null, val edited: Boolean = false)
internal data class HomeLogRow(val host: String, val source: String, val event: VibeEvent) {
    val key get() = "$host:${event.seq}"
}

// One owner per AppModel. Neither the Android saved-state registry nor LocalState owns these buffers.
internal class VibeMemory(geometry: kim.jujin.dglc.storage.WorkspaceRepository? = null,
                          private val yolo: () -> Boolean = { false },
                          internal val fastAgreed: (String, String) -> Boolean = { _, _ -> false },
                          internal val agreeFast: (String, String) -> Boolean = { _, _ -> true },
                          private val runnerTarget: (HostProfile) -> Boolean = { true },
                          private val live: (ClientConnection) -> Boolean = { true }) {
    val tabs = VibeTabs(geometry)
    // A null receipt keeps a rejected target covered until the user retries or navigates away.
    private data class PageSelection(val page: VibeTab, val receipt: String?)
    private var selecting by mutableStateOf<PageSelection?>(null)
    val selectionRejected get() = selecting?.let { it.receipt == null } == true
    val requestedPage get() = pending?.let { request ->
        VibeTab(screen, host, request.str("project"),
            if (request["latest"] == JsonPrimitive(true)) null else request.str("conversation"))
    } ?: selecting?.page
    private val pendingDeletes = mutableMapOf<String, Pair<String, String>>()
    private val pendingResumes = mutableMapOf<String, PageSelection>()
    val loadingPage get() = pending != null || selecting != null ||
        (screen in listOf(VibeScreen.Chat, VibeScreen.Code, VibeScreen.Files, VibeScreen.Changes,
            VibeScreen.Diff, VibeScreen.Tasks, VibeScreen.Logs) &&
            tabs.foreground?.let { it.host != host || !it.matches(overview) } == true)
    var screen by mutableStateOf(VibeScreen.Home)
    val onHome get() = screen == VibeScreen.Home || screen == VibeScreen.HomeLogs
    private val history = mutableListOf<VibePlace>()
    private val forward = mutableListOf<VibePlace>()
    val docks = VibeDocks()
    var popup by mutableStateOf<VibeScreen?>(null)
        private set
    private var expandedDraft by mutableStateOf<String?>(null)
    val draftExpanded get() = expandedDraft == key && canEditDraft

    fun expandDraft(chatKey: String) {
        if (chatKey == key && canEditDraft && popup == null && prompt == null) expandedDraft = chatKey
    }

    fun collapseDraft() { expandedDraft = null }

    /** Opened from the menu of a listed project. It lies over everything and never belongs to the open chat. */
    var sheet by mutableStateOf<ProjectSheet?>(null)
    var category by mutableStateOf<VibeCategory?>(null)
    private var modelParent: VibeScreen? = null
    /** Lies over the Models & roles settings and ends with them. */
    var setupImport by mutableStateOf<SetupImport?>(null)
    val modelsOverSettings get() = popup == VibeScreen.Models && modelParent == VibeScreen.Settings
    var browseHost by mutableStateOf<String?>(null)
    var usageHost by mutableStateOf<String?>(null)
    val projectHost get() = browseHost ?: host
    val projectState get() = hosts[projectHost] ?: VibeHostOverview()
    private var registration: Pair<String,String>? = null
    private data class FileRequest(val chat: String, val receipt: String, val path: String)
    private var openingFile: FileRequest? = null
    var dockedTerminal by mutableStateOf(false)
    var workingFocus by mutableStateOf(false)
    val terminalInputAllowed get() = terminalVisible && !search && (screen == VibeScreen.Terminal || !workingFocus)
    /** The chats whose questions can be read right now. The workspace reports what it draws; Home only counts them. */
    @Volatile var chatsOnScreen = emptySet<String>()
    fun readableChats(center: Boolean, right: VibeScreen?, open: Boolean): Set<String> {
        val pages = listOf(VibeScreen.Chat, VibeScreen.Tasks)
        if (draftExpanded || prompt != null || sheet != null || popup != null && popup != VibeScreen.Approval) return emptySet()
        return buildSet {
            if (open && (popup == VibeScreen.Approval || center && screen in pages || right in pages)) add(overview.conversation)
            if (center) tabs.background.filter { it.screen in pages }.mapNotNullTo(this) { it.conversation }
        }
    }
    val terminalVisible get() = (screen == VibeScreen.Terminal || dockedTerminal) &&
        popup == null && prompt == null && sheet == null && !loadingPage && !draftExpanded

    fun closePopup() {
        popup = null
        modelParent = null
        setupImport = null
        category = null
        browseHost = null
        registration = null
    }

    fun dismissPopup() {
        val copying = setupImport
        if (copying != null) {
            when {
                // What was sent goes on, like any other save.
                copying.saving -> closePopup()
                copying.review != null -> copying.review = null
                else -> setupImport = null
            }
        } else if (popup == VibeScreen.Models && modelParent != null) {
            popup = modelParent
            modelParent = null
        } else closePopup()
    }

    fun showCategory(item: VibeCategory) {
        modelParent = null
        category = item
        go(VibeScreen.Settings)
    }

    // Project setup is addressed independently of the editor and terminal.
    // Only these commands are allowed to use a browsed host.
    private fun runnerReady(client: ClientConnection): Boolean {
        val status = client.status.value
        return runnerTarget(client.host) && !status.checking && !status.recovering &&
            status.phase in setOf(Phase.Ready, Phase.Selecting, Phase.MissingSession)
    }

    fun projectRequest(q: JsonObject, expected: Long = projectState.version): String? {
        val id = projectHost
        val state = projectState
        val op = q.str("op")
        val client = source(id)
        if (op !in listOf("install","register","importSession") || state.busy || !state.connected ||
            state.version != expected || client == null ||
            (id == host && pending != null && !(op == "install" && q["automatic"] == JsonPrimitive(true))) ||
            (op == "install" && (state.runnerAction == null || !runnerReady(client)))) {
            warning = t("vibe.stale")
            return null
        }
        val receipt = runCatching { client.vibeRequest(expected,q.toString()) }.getOrNull()
        if (receipt == null) warning = t("vibe.stale") else {
            if (op == "register") registration = id to receipt
            hosts[id] = state.copy(busy = true)
            refresh++
        }
        return receipt
    }

    fun autoUpdateRunner(client: ClientConnection, enabled: Boolean) {
        val state = projectState
        if (!enabled || onHome && popup != VibeScreen.Projects || sheet != null ||
            prompt?.let { it.sessions?.current(this) != true } == true || source(projectHost) !== client ||
            !runnerReady(client) || state.error.isNotEmpty() ||
            state.runner?.canAutoUpdate != true || state.runnerAction == null) return
        projectRequest(command("install", "confirmed" to true, "automatic" to true), state.version)
    }

    fun confirmInstall(id: String = projectHost, state: VibeHostOverview = projectState) {
        if (id != projectHost || state !== projectState) return
        val label = state.runnerAction ?: return
        val source = source(id) ?: return
        val generation = source.generation
        val version = state.version
        ask(label, context = source.host.alias + "\n" + state.runnerConsent) {
            if (id == projectHost && source(id) === source && source.generation == generation)
                projectRequest(command("install","confirmed" to true),version)
            else warning = t("vibe.stale")
        }
    }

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
        clients.remove(id)
        generations.remove(id)
        val old = hosts[id] ?: return
        val error = t(if (old.busy) "vibe.uncertain" else "vibe.offline")
        accept(id, old.copy(version = 0, connected = false, busy = false, progress = null, timing = null, ack = "", error = error,
            references = null, folders = null, archivedChats = null, imports = emptyList(), homeLoading = false, detail = null, checkingAgents = emptyList(),
            checkingUsage = emptyList()))
    }

    fun bind(client: ClientConnection) {
        val id = client.host.id
        val generation = client.generation
        if (clients[id] === client && generations[id] == generation) return
        if (id in clients) unbind(id)
        if (id == host && !onHome && pending == null) {
            // The visible page may have changed while the previous connection was busy.
            // Only restore selection. A lost mutation is never queued on a new connection.
            val page = requestedPage ?: tabs.foreground?.takeIf { it.host == id && it.screen == screen }
            selecting = null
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
    val running get() = overview.running
    val canSubmit get() = overview.connected && !overview.busy && !loadingPage
    /** During a request the main agent gets it as soon as it can. One that is stopping takes nothing in. */
    val canSend get() = canSubmit && !archived && overview.status != "stopping"
    /** An archived chat can be read, and its draft stays, but nothing runs in it until it is resumed. */
    val archived get() = overview.let { state ->
        state.conversation.isNotEmpty() && state.conversations.any { it.id == state.conversation && it.archived != 0 }
    }
    val canEditDraft get() = !loadingPage && !archived
    val project get() = overview.projects.find { it.id == overview.project }
    val chat get() = if (loadingPage) null else overview.conversations.find { it.id == overview.conversation }
    val scope get() = "$host:${overview.project}"
    val key get() = "$scope:${overview.conversation}"
    val drafts = mutableStateMapOf<String, TextFieldValue>()
    fun hasDraft(chatKey: String) = drafts[chatKey]?.text?.isNotBlank() == true
    var reference by mutableStateOf<ReferenceSearch?>(null)
    val pendingDrafts = mutableMapOf<String, PendingDraft>()
    // Only explicit overrides travel with the first send. Empty fields keep tracking
    // the project's defaults, even while another device edits those defaults.
    private val overrides = mutableStateMapOf<String, JsonObject>()
    val initialOptions get() = if (overview.conversation.isEmpty()) overrides[key] else null
    /** Chats whose next request stops after its plan. */
    private val plans = mutableStateMapOf<String, Unit>()
    // A plan switched back off and a successfully sent first message both leave an empty slot.
    // While the protected copy is unreadable, remember that these slots were deliberately cleared.
    internal var editsBeforeRestore by mutableStateOf<Set<String>?>(null)
    private fun recordDraftChange(chatKey: String) {
        editsBeforeRestore?.let { if (isNewChatKey(chatKey)) editsBeforeRestore = it + chatKey }
    }
    fun savedDrafts(): Map<String, SavedDraft> {
        val fields = drafts.toMap()
        val options = overrides.toMap()
        val planned = plans.toMap()
        return (fields.keys + options.keys + planned.keys).filter(::isNewChatKey).associateWith { key ->
            val field = fields[key] ?: TextFieldValue()
            SavedDraft(field.text, field.selection.start, field.selection.end, options[key], key in planned)
        }.filterValues { it.text.isNotEmpty() || it.initial != null || it.plan }
    }
    /** What is already being written wins over the copy from an earlier session. */
    fun restoreDrafts(saved: Map<String, SavedDraft>) {
        for ((key, draft) in saved) {
            if (!isNewChatKey(key) || key in editsBeforeRestore.orEmpty() ||
                key in drafts || key in overrides || key in plans) continue
            if (draft.text.isNotEmpty()) drafts[key] = draft.field()
            if (draft.initial != null) overrides[key] = draft.initial
            if (draft.plan) plans[key] = Unit
        }
        editsBeforeRestore = null
    }
    val choices = mutableStateMapOf<QuestionKey, Set<Int>>()
    var planning: Boolean
        get() = key in plans
        set(on) {
            if (!canEditDraft || on == planning) return
            markDraftEdited()
            if (on) plans[key] = Unit else plans.remove(key)
        }

    // A round trip back to the same text or options is still a new edit.
    private fun markDraftEdited() {
        recordDraftChange(key)
        val sent = pendingDrafts[host] ?: return
        if (sent.key == key && !sent.edited) pendingDrafts[host] = sent.copy(edited = true)
    }

    fun updateDraft(value: TextFieldValue) {
        if (!canEditDraft) return
        val sent = pendingDrafts[host]
        if (sent != null && (sent.value != value.text ||
                value.composition != null && value.composition != sent.composition)) markDraftEdited()
        drafts[key] = value
    }

    val composerChoice get() = chat?.profile as? JsonObject ?: initialOptions?.get("profile")
        ?: project?.settings.getField("main")
    val composerProfile get() = composerChoice.profile()
    /** The chosen collaboration level. It only takes effect once the project has roles. */
    val level get() = chat?.orchestrate ?: (initialOptions?.get("orchestrate") as? JsonPrimitive)?.intOrNull
        ?: collaborationLevel(project?.settings)

    fun previewChat(page: VibeTab): VibeConversation? {
        val state = hosts[page.host]
        return state?.conversations?.find { state.project == page.project && it.id == page.conversation }
            ?: tabs.snapshot(page)?.conversations?.firstOrNull()
    }

    fun previewProfile(page: VibeTab): String {
        val choice = when (page.conversation) {
            null -> return ""
            "" -> overrides[page.key]?.get("profile")
            else -> previewChat(page)?.profile as? JsonObject
        }
        val project = hosts[page.host]?.projects?.find { it.id == page.project }
            ?: tabs.snapshot(page)?.projects?.firstOrNull()
        return (choice ?: project?.settings.getField("main")).profile()
    }

    private fun setInitialOption(name: String, value: JsonElement) {
        if (project == null || loadingPage || overview.conversation.isNotEmpty()) return
        if (initialOptions?.get(name) == value) return
        markDraftEdited()
        overrides[key] = JsonObject(initialOptions.orEmpty() + (name to value))
    }
    fun chooseDraftFast(agent: String, on: Boolean) {
        if (project == null || loadingPage || overview.conversation.isNotEmpty() || initialOptions.fastOn(agent) == on) return
        markDraftEdited()
        val options = initialOptions ?: JsonObject(emptyMap())
        val agents = (options["fast"] as? JsonObject).orEmpty()
        val next = options.withFast(if (on) agents + (agent to JsonPrimitive(true)) else agents - agent)
        if (next == null) overrides.remove(key) else overrides[key] = next
    }
    fun chooseLevel(level: Int, version: Long = overview.version) {
        if (overview.conversation.isEmpty()) setInitialOption("orchestrate", JsonPrimitive(level))
        else submit(command("orchestrate", "level" to level), version)
    }
    fun chooseProfile(profile: JsonObject): Boolean {
        if (picker == "chat" && overview.conversation.isEmpty()) {
            setInitialOption("profile", profile)
            return true
        }
        val request = modelRequest(profile) ?: run { warning = t("vibe.stale"); return false }
        return submit(request) != null
    }
    val documents = mutableStateMapOf<Pair<String,String>, VibeBuffer>()
    val active = mutableStateMapOf<String,String>()
    val trees = mutableStateMapOf<String,VibeDetail>()
    val changes = mutableStateMapOf<String,VibeDetail>()
    val diffs = mutableStateMapOf<String,VibeDetail>()
    val comments = mutableStateMapOf<String,List<VibeReviewComment>>()
    val lists = mutableMapOf<String,LazyListState>()
    private val tools = mutableStateMapOf<String, Set<Long>>()
    private val groups = mutableStateMapOf<String, Set<Long>>()
    val expandedTools get() = tools[key].orEmpty()
    val unfoldedTools get() = groups[key].orEmpty()
    fun toolExpanded(seq: Long) = seq in expandedTools
    fun toggleTool(seq: Long) {
        tools[key] = if (toolExpanded(seq)) expandedTools - seq else expandedTools + seq
    }
    fun toggleGroup(run: VibeChatRow.Tools) {
        groups[key] = if (run.open) unfoldedTools - run.anchor else unfoldedTools + run.anchor
        if (run.open && expandedTools.isNotEmpty()) tools[key] = expandedTools - run.older.map { it.seq }.toSet()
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
    private val logs = mutableMapOf<String, LogState>()
    val logState get() = logs.getOrPut(if (onHome) "home" else key) { LogState() }
    var prompt by mutableStateOf<VibePrompt?>(null)
    var response by mutableStateOf(TextFieldValue())
    var query by mutableStateOf("")
    var search by mutableStateOf(false)
    var picker by mutableStateOf("")
    val task get() = if (onHome || loadingPage) "" else logState.task
    private var assignment by mutableStateOf<VibeApproval?>(null)
    val selectedTask get() = overview.tasks.find { it.id == task }
    val planApproval get() = overview.approvals.singleOrNull { it.kind == "plan" || it.kind == "limit" }
    val staleAssignment get() = picker.startsWith("task:") &&
        (archived || assignment == null || assignment != planApproval || overview.status != "waiting" ||
            picker != "task:$task" || selectedTask?.status != "proposed")

    fun pickTaskModel() {
        if (archived || selectedTask?.status != "proposed") return
        assignment = planApproval ?: return
        picker = "task:$task"
        go(VibeScreen.Models)
    }

    fun modelRequest(profile: JsonObject): JsonObject? {
        if (staleAssignment) return null
        if (picker.startsWith("add:")) return command("model", "picker" to "add",
            "profile" to profile, "text" to picker.substringAfter(':'))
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
        val page = requestedPage ?: return
        pending = null
        if (!overview.installed) {
            selecting = PageSelection(page, null)
            go(VibeScreen.Projects)
            return
        }
        val receipt = submit(request)
        selecting = PageSelection(page, receipt)
        if (openingLog != null) {
            logReceipt = receipt
            if (receipt == null) {
                back()
                warning = t("vibe.stale")
            }
        }
    }

    private fun place() = VibePlace(screen, host, overview.project, overview.conversation, active[scope])

    /**
     * On a phone only a page opened from another one adds a step back. A [tab] of the bottom bar or
     * another project takes the place of the open page, and an open page below is returned to.
     */
    fun go(to: VibeScreen, switching: Boolean = false, tab: Boolean = false) {
        collapseDraft()
        if (to in listOf(VibeScreen.Projects,VibeScreen.Settings,VibeScreen.Approval,VibeScreen.Models,VibeScreen.Usage,
            VibeScreen.Team)) {
            if (to == VibeScreen.Models) modelParent = popup
            if (to == VibeScreen.Projects && popup != to) browseHost = null
            setupImport = null
            popup = to
            return
        }
        closePopup()
        docks.revealChat()
        if (switching || screen != to) {
            reference = null
            openingFile = null
        }
        openingLog = null
        if (to == VibeScreen.Home) {
            docks.explorer = null
            docks.bottom = null
            forward.clear()
            history.clear()
            pending = null
            warning = ""
        } else if (!tabs.wide && (switching || tab)) {
            while (history.lastOrNull()?.onHome == false) history.removeLastOrNull()
            if (onHome) history.add(place())
            // The Files tab goes straight to an open file. Its folder is one step back.
            if (to == VibeScreen.Code) history.add(place().copy(screen = VibeScreen.Files))
            forward.clear()
        } else if (screen != to || switching) {
            val here = place()
            val below = if (tabs.wide) -1 else history.indexOfLast { it.copy(file = here.file) == here.copy(screen = to) }
            if (below < 0) history.add(here) else history.subList(below, history.size).clear()
            forward.clear()
        }
        if (to == VibeScreen.Code || to == VibeScreen.Diff) docks.explorer = null
        screen = to
        if (to == VibeScreen.Home || to == VibeScreen.Terminal || switching) selecting = null
        if (!switching) tabs.show(this)
    }

    fun activatePage(page: VibeTab?) {
        val interrupted = selecting != null || pending != null
        openingFile = null
        reference = null
        openingLog = null
        closePopup()
        docks.revealChat()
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
        if (wasHome || interrupted || !page.matches(overview) || !overview.connected || overview.busy) {
            pending = page.selection()
        }
        refresh++
    }

    fun back() {
        if (draftExpanded) { collapseDraft(); return }
        if (popup != null) { dismissPopup(); return }
        if (docks.trayMaximized) { docks.trayMaximized = false; return }
        if (tabs.wide && docks.bottom != null) { docks.close(Dock.Bottom); return }
        previousPage()
    }

    fun previousPage() {
        val previous = history.removeLastOrNull() ?: run { go(VibeScreen.Home); return }
        forward.add(place())
        restore(previous)
    }

    fun next() {
        val next = forward.removeLastOrNull() ?: return
        history.add(place())
        restore(next)
    }

    private fun restore(place: VibePlace) {
        openingFile = null
        reference = null
        openingLog = null
        selecting = null
        pending = null
        warning = ""
        docks.revealChat()
        host = place.host
        if (place.project.isNotEmpty() && place.screen !in listOf(VibeScreen.Home, VibeScreen.HomeLogs)) {
            val project = "$host:${place.project}"
            place.file?.takeIf { documents.containsKey(project to it) }?.let { active[project] = it }
            if (overview.project != place.project || overview.conversation != place.conversation) {
                pending = command("snapshot", "project" to place.project, "conversation" to place.conversation)
            }
        }
        screen = if (place.screen == VibeScreen.Code && active["$host:${place.project}"] == null)
            VibeScreen.Chat else place.screen
        tabs.show(this)
    }

    fun ask(label: String, hint: String = "", context: String = "", confirm: (String) -> Unit) {
        response = TextFieldValue()
        prompt = VibePrompt(label, hint, context, confirm)
    }
    fun submit(q: JsonObject, expected: Long = overview.version,
               rejected: (String?) -> Unit = { warning = t("vibe.stale") }): String? {
        val client = source(host)
        if (client == null || !overview.connected || overview.busy || pending != null || expected != overview.version ||
            (q.str("op") != "snapshot" && loadingPage) || archived && q.blockedWhileArchived()) {
            rejected("StaleGeneration")
            return null
        }
        val sending = q.str("op") == "send"
        val initial = if (sending) initialOptions else null
        val request = JsonObject(buildMap {
            putAll(q)
            initial?.let(overview::supportedOptions)?.let { put("initial", it) }
            // Only a new run takes the device's choice. The host keeps it for the whole run.
            if (sending || q.str("op") == "restart") put("yolo", JsonPrimitive(yolo()))
        })
        val result = runCatching { client.vibeRequest(expected, request.toString()) }
        val id = result.getOrNull()
        if (id.isNullOrBlank()) {
            rejected((result.exceptionOrNull() as? VibeRequestRejected)?.code)
            return null
        }
        warning = ""
        if (q.str("op") == "delete") pendingDeletes[host] = id to key
        if (q.str("op") == "archive" && archived)
            pendingResumes[host] = PageSelection(VibeTab(screen, host, overview.project, overview.conversation), id)
        if (sending) {
            // A submodule prompt sends its own message and never consumes composer text.
            val text = q.str("text").takeUnless { "target" in q }
            pendingDrafts[host] = PendingDraft(id, key, text, initial, plan = planning,
                consumePlan = q["plan"] == JsonPrimitive(true), composition = drafts[key]?.composition)
        }
        // Lock controls before the next frame can deliver another click.
        hosts[host] = overview.accepting(q)
        refresh++
        return id
    }
    fun confirm(label: String, q: JsonObject, context: String = "", hint: String = "", hooks: HookReview? = null) {
        val original = overview
        val selected = host
        val client = source(host)
        val generation = client?.generation
        val op = q.str("op")
        val role = q.str("role")
        val roles = project?.settings.getField("roles")
        val editingRole = op in setOf("addRole", "renameRole", "rolePrompt")
        ask(t(label), hint, context) { value ->
            if (host != selected || client == null || source(host) !== client || client.generation != generation) {
                warning = t("vibe.stale")
                return@ask
            }
            // A role edit survives chat progress only while the reviewed project is unchanged.
            val agent = q.str("agent")
            val refresh = when {
                editingRole -> overview.connected && overview.installed && project != null && !loadingPage
                op == "hook" || op == "removeRole" -> original.checkingAgents != overview.checkingAgents &&
                    original.agents.find { it.agent == agent } == overview.agents.find { it.agent == agent }
                else -> false
            }
            val version = if (refresh &&
                original.project == overview.project && original.conversation == overview.conversation &&
                original.projects.find { it.id == original.project } == project)
                overview.version else original.version
            if (op == "addRole") {
                if (version != overview.version || roleInputError(op, role, roles, value) != null) {
                    warning = t("vibe.stale")
                    return@ask
                }
                picker = "add:${value.trim()}"
                go(VibeScreen.Models)
                return@ask
            }
            submit(buildJsonObject {
                q.forEach { (k,v) -> put(k,v) }; put("confirmed", true)
                hooks?.detailChoice?.let { put("detailed", it) }
                if (hint.isNotEmpty()) put("text", value)
            }, version)
        }
        if (editingRole) {
            val initial = if (op == "rolePrompt") roles.getField(role).str("prompt") else role
            response = TextFieldValue(initial, TextRange(initial.length))
            prompt = prompt?.copy(action = t(when (op) {
                "addRole" -> "vibe.choose"
                "rolePrompt" -> "common.save"
                else -> label
            }), roleError = { roleInputError(op, role, roles, it) })
        }
        if (hooks != null) prompt = prompt?.copy(hooks = hooks)
        if (q.str("op") == "decide") {
            original.approvals.firstOrNull {
                it.kind == "question" && it.id == q.str("approval") && it.revision.toString() == q.str("revision")
            }?.let { prompt = prompt?.copy(question = QuestionKey(host, it.id, it.revision)) }
        }
    }
    fun send() {
        if (!canSend) return
        val draft = drafts[key] ?: return
        // A touched button leaves the focus in the field, so Android keyboards keep composing the last word.
        // The draft already includes that word. Enter stays with the keyboard, see draftEnter.
        if (draft.text.isBlank()) return
        if (composerProfile.isEmpty()) {
            picker = "chat"
            go(VibeScreen.Models)
            return
        }
        val aside = asideQuestion(draft.text)
        if (aside != null && chat == null) warning = t("vibe.aside_first")
        if (aside != null && (chat == null || aside.isEmpty())) return
        val receipt = submit(JsonObject(buildMap {
            putAll(command("send","text" to draft.text))
            if (running) {
                // Every piece of a streaming answer changes the version. Name the chat instead.
                put("project", JsonPrimitive(overview.project))
                put("conversation", JsonPrimitive(overview.conversation))
            } else if (aside == null && planning) put("plan", JsonPrimitive(true))
        }))
        if (receipt != null) collapseDraft()
    }
    fun attach(value: String): Boolean {
        val old = drafts[key] ?: TextFieldValue()
        if (!canEditDraft || old.composition != null) return false
        reference = null
        updateDraft(old.insertDraft(value))
        if (screen == VibeScreen.Code || screen == VibeScreen.Diff) docks.revealChat()
        else go(VibeScreen.Chat)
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
    /** The file that the read-only preview shows, if any. */
    var preview by mutableStateOf<VibePreview?>(null)

    fun openFile(name: String) {
        previewLink(project?.path.orEmpty(), name)?.let {
            preview = VibePreview(host, scope, it)
            return
        }
        if (documents.containsKey(scope to name)) { active[scope] = name; go(VibeScreen.Code) }
        val receipt = submit(command("file", "name" to name)) ?: return
        openingFile = FileRequest(key,receipt,name)
    }

    fun closeFile(target: Pair<String,String>) {
        if (target.first != scope || documents[target]?.editor?.saving != false) return
        documents.remove(target)
        if (openingFile?.path == target.second) openingFile = null
        fun closed(place: VibePlace) = place.screen == VibeScreen.Code &&
            "${place.host}:${place.project}" == target.first && place.file == target.second
        history.removeAll(::closed)
        forward.removeAll(::closed)
        if (active[scope] != target.second) return
        val next = documents.keys.firstOrNull { it.first == scope }
        if (next == null) {
            active.remove(scope)
            // The Files tab remains an empty editor beside its conversation.
            if (tabs.wide && screen == VibeScreen.Code) return
            tabs.closeFiles(scope)
            screen = VibeScreen.Chat
            if (history.lastOrNull() == place()) history.removeLast()
            go(VibeScreen.Chat, tab = true)
        } else active[scope] = next.second
    }

    private fun acceptSelection(id: String, state: VibeHostOverview) {
        val selection = selecting ?: return
        val page = selection.page
        if (page.host != id || selection.receipt == null) return
        if (!state.connected || !state.installed || (!state.busy && state.error.isNotEmpty())) {
            selecting = selection.copy(receipt = null)
            if (state.error.isNotEmpty()) warning = state.error
        } else if (!state.busy && state.ack == selection.receipt) {
            // A deleted conversation can return an empty ID even with the right receipt.
            if (page.project != state.project || (page.conversation != null && page.conversation != state.conversation)) {
                selecting = selection.copy(receipt = null)
                warning = t("vibe.stale")
                return
            }
            selecting = null
            if (page.conversation == null) tabs.resolved(page, state)
        }
    }

    fun accept(id: String, state: VibeHostOverview) {
        // An old reply cannot unlock a comparison or complete its receipt.
        if (state.connected && setupImport?.review?.target?.host == id) {
            val version = hosts[id]?.version ?: 0L
            if (state.version < version || state.version == version && importRecheck(id) == null) return
        }
        fun expired(key: QuestionKey) = key.host == id && (!state.connected ||
            state.approvals.none { it.kind == "question" && it.id == key.id && it.revision == key.revision })
        choices.keys.filter(::expired).forEach { choices.remove(it) }
        if (prompt?.question?.let(::expired) == true) {
            prompt = null
            response = TextFieldValue()
        }
        if (!state.connected && sheet?.host == id) sheet?.disconnected()
        val previous = hosts.put(id, state)
        if (id == host && (expandedDraft != key || archived)) collapseDraft()
        if (previous != null && (previous.project != state.project || previous.conversation != state.conversation))
            tabs.remember(id, previous)
        val deleted = if (!state.busy) pendingDeletes.remove(id) else null
        val resume = if (!state.busy) pendingResumes.remove(id) else null
        if (deleted != null && state.connected && state.error.isEmpty() && state.ack == deleted.first) {
            // No row leads to this draft any more.
            drafts.remove(deleted.second)
            plans.remove(deleted.second)
        }
        if (id == host && pending == null && !onHome && registration?.first != id && prompt?.sessions == null) {
            if (selecting != null) acceptSelection(id, state)
            else if (resume != null && state.connected && (!state.installed || !resume.page.matches(state) ||
                    state.ack != resume.receipt || state.error.isNotEmpty() || chat?.archived != 0)) {
                // An archive command toggles state. Never retry it automatically on an ambiguous reply.
                warning = state.error.ifEmpty { t("vibe.uncertain") }
                if (!resume.page.matches(state) || !archived) selecting = resume.copy(receipt = null)
            }
            else if (deleted != null && state.connected && state.error.isEmpty() && state.ack == deleted.first &&
                state.conversation.isEmpty()) tabs.deleted(deleted.second, state.project)
        }
        if (id == projectHost && prompt?.folders != null && (!state.connected || !state.installed)) prompt = null
        if (registration?.first == id && !state.busy) {
            val matches = registration?.second == state.ack && id == projectHost &&
                state.connected && state.projects.any { it.id == state.project }
            registration = null
            if (matches) openProject(id,state.project,state.conversation)
        }
        // Don't expose the previous conversation while an explicit event target is loading.
        val target = openingLog
        if (target != null && target.host == id && (!state.connected || (pending == null && !state.busy))) {
            openingLog = null
            if (!state.connected || !state.installed || state.error.isNotEmpty() || state.ack != logReceipt ||
                target.event.project != state.project || target.event.conversation != state.conversation) {
                back()
                warning = state.error.ifEmpty { t("vibe.stale") }
            }
        }
        refreshImport(id)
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
        if (id == host && (!state.connected || !state.installed || reference?.key != chatKey || archived)) reference = null
        if (!state.busy) {
            pendingDrafts.remove(id)?.let { sent ->
                if (sent.value == null || !state.connected || !state.installed || state.error.isNotEmpty() || state.ack != sent.id ||
                    state.conversation.isBlank()) return@let
                // A first send creates a conversation. Every later send must name the original one.
                if (sent.key == "$projectKey:") tabs.sent(sent.key, state.conversation)
                else if (sent.key != chatKey) return@let

                val draft = drafts[sent.key] ?: return@let
                if (sent.edited || draft.text != sent.value || overrides[sent.key] != sent.initial ||
                    (sent.key in plans) != sent.plan ||
                    (draft.composition != null && draft.composition != sent.composition)) return@let

                recordDraftChange(sent.key)
                drafts.remove(sent.key)
                overrides.remove(sent.key)
                // Side questions and messages during a run leave the next run's plan switch alone.
                if (sent.consumePlan) plans.remove(sent.key)
                if (reference?.key == sent.key) reference = null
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
        val request = openingFile?.takeIf { id == host && !state.busy }
        if (request != null) openingFile = null
        val detail = state.detail ?: return
        if (state.busy || (detail == previous?.detail && previous.ack == state.ack && previous.project == state.project)) return
        if (detail.folder.isNotEmpty()) trees[projectKey] = detail
        if (detail.git || detail.modules.isNotEmpty()) {
            changes[chatKey] = detail
            if (detail.file.isEmpty()) {
                diffs.remove(chatKey)
                if (host == id && screen == VibeScreen.Diff && !loadingPage) go(VibeScreen.Changes)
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
        val requested = request == FileRequest(chatKey, state.ack, doc.file) && state.connected && !loadingPage
        if (requested || projectKey !in active) active[projectKey] = doc.file
        if (requested && !onHome && popup == null && prompt == null) go(VibeScreen.Code)
    }
}
