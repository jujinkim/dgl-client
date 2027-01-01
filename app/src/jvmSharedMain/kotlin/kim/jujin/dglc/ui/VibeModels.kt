package kim.jujin.dglc.ui

import kim.jujin.dglc.core.agentName
import kim.jujin.dglc.core.t
import kim.jujin.dglc.core.tr
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

// Native snapshots are intentionally separate from the persistent settings schema.
internal val vibeJson = Json { ignoreUnknownKeys = true; classDiscriminator = "kind" }

internal fun VibeHostOverview.restartRequest(): JsonObject? =
    if (connected && !busy && run.isNotEmpty() && status in listOf("failed", "stopped") &&
        conversations.none { it.id == conversation && it.archived != 0 })
        command("restart", "run" to run) else null

@Serializable internal data class VibeHostOverview(
    val version: Long = 0,
    val connected: Boolean = false,
    val installed: Boolean = false,
    val busy: Boolean = false,
    val busyAgent: String = "",
    val error: String = "",
    val ack: String = "",
    val projects: List<VibeProject> = emptyList(),
    val project: String = "",
    val summaries: List<VibeSummary> = emptyList(),
    val conversations: List<VibeConversation> = emptyList(),
    val conversation: String = "",
    val agents: List<VibeAgent> = emptyList(),
    val checkingAgents: List<String> = emptyList(),
    /** By provider, only for the open chat or for the models of a new one. */
    val fast: Map<String, VibeFast> = emptyMap(),
    val usage: List<VibeUsage> = emptyList(),
    val checkingUsage: List<String> = emptyList(),
    val homeEvents: List<VibeEvent> = emptyList(),
    val homeOlder: Boolean = false,
    val homeLoading: Boolean = false,
    val homeError: String = "",
    val events: List<VibeEvent> = emptyList(),
    val messages: List<VibeMessage> = emptyList(),
    val tasks: List<VibeTask> = emptyList(),
    val approvals: List<VibeApproval> = emptyList(),
    val workspaces: List<VibeChanges> = emptyList(),
    val run: String = "",
    val status: String = "",
    val progress: VibeProgress? = null,
    val timing: VibeTiming? = null,
    val target: String = "",
    val seq: Long = 0,
    val git: JsonElement = JsonNull,
    val detail: VibeDetail? = null,
    val references: VibeReferences? = null,
    val folders: VibeFolders? = null,
    val imports: List<VibeImport> = emptyList(),
    val older: Boolean = false,
    val archivedChats: VibeArchivedChats? = null,
    val runner: VibeRunner? = null,
) {
    val running: Boolean get() = status in listOf("running", "waiting", "stopping")
    val runTiming get() = timing?.takeIf { connected && run.isNotEmpty() && it.run == run }
}

@Serializable internal data class VibeRunner(
    val installedVersion: String,
    val bundledVersion: String,
    val updateAvailable: Boolean,
    val installedNewer: Boolean,
    val canAutoUpdate: Boolean,
)

internal val VibeHostOverview.runnerAction: String? get() = when {
    installed || busy || !connected || runner == null && error.isNotEmpty() -> null
    runner?.installedVersion.isNullOrEmpty() -> t("vibe.install")
    runner?.installedNewer == true -> t("vibe.runner_downgrade")
    else -> t("vibe.runner_reinstall")
}

internal val VibeHostOverview.runnerNotice: String get() = when {
    busy -> t("files.loading")
    runner == null -> error.ifEmpty { t("vibe.consent") }
    runner.installedVersion.isEmpty() -> t("vibe.consent")
    runner.installedVersion == "?" -> tr("vibe.runner_unknown", runner.bundledVersion)
    runner.updateAvailable -> tr("vibe.runner_update", runner.installedVersion, runner.bundledVersion)
    runner.installedNewer -> tr("vibe.runner_newer", runner.installedVersion, runner.bundledVersion)
    else -> tr("vibe.runner_different", runner.installedVersion)
}

internal val VibeHostOverview.runnerConsent: String get() =
    listOf(runnerNotice, t("vibe.consent")).distinct().joinToString("\n")

// The core validates the metrics version and converts only live clocks to device time.
@Serializable internal data class VibeTiming(
    val run: String,
    val userSeq: Long? = null,
    val summary: VibeTimeLine,
    val steps: List<VibeTimeLine> = emptyList(),
    val tasks: Map<String, List<VibeTimeLine>> = emptyMap(),
)

@Serializable internal data class VibeTimeLine(val text: String, val sinceMs: Long? = null) {
    fun display(now: Long): String {
        val seconds = (now - (sinceMs ?: return text)).coerceAtLeast(0) / 1000
        return text + "  " + (seconds / 60).toString().padStart(2, '0') + ":" +
            (seconds % 60).toString().padStart(2, '0')
    }
}

@Serializable internal data class VibeProgress(
    val phase: String,
    val agents: String = "",
    val detail: String = "",
    val started: Double? = null,
    val animated: Boolean = false,
    val deadline: Double? = null,
)

@Serializable internal data class VibeFolders(
    val id: String,
    val loading: Boolean = false,
    val failed: Boolean = false,
    val path: String = "",
    val parent: String = "",
    val entries: List<VibeFolder> = emptyList(),
    val page: Long = 0,
    val more: Boolean = false,
    val tmux: VibeSession? = null,
)

@Serializable internal data class VibeSession(val session: String, val name: String, val root: String = "")

@Serializable internal data class VibeFolder(val name: String, val path: String)

@Serializable internal data class VibeReferences(
    val id: String = "",
    val loading: Boolean = false,
    val failed: Boolean = false,
    val paths: List<String> = emptyList(),
    val truncated: Boolean = false,
)

@Serializable internal data class VibeArchivedChats(
    val id: String = "",
    val project: String = "",
    val loading: Boolean = false,
    val failed: Boolean = false,
    val conversations: List<VibeConversation> = emptyList(),
)

@Serializable internal data class VibeProject(
    val id: String = "",
    val name: String = "",
    val path: String = "",
    val revision: Long = 0,
    val settings: JsonElement = JsonNull,
) {
    val autoArchiveDays: Int
        get() = ((settings as? JsonObject)?.get("autoArchiveDays") as? JsonPrimitive)
            ?.takeUnless { it.isString }?.intOrNull?.takeIf { it in 0..15 } ?: 0

    /** What happens beyond how many tasks of one YOLO request. Null if the runner is too old to know it. */
    val yoloCap: Pair<String, Int>?
        get() {
            val cap = settings.getField("yoloCap") ?: return null
            val mode = cap.str("mode").takeIf { it in setOf("warn", "block", "off") } ?: return null
            val tasks = (cap.getField("tasks") as? JsonPrimitive)?.takeUnless { it.isString }?.intOrNull
            return tasks?.takeIf { it in 16..512 }?.let { mode to it }
        }
}

/** What the open project would take over from another one of this host. [token] names the compared state of both. */
@Serializable internal data class VibeImport(
    val project: String = "",
    val name: String = "",
    val path: String = "",
    val token: String = "",
    val ready: Boolean = false,
    val notice: String = "",
    val items: List<VibeImportItem> = emptyList(),
)

/** Both values are a profile or null, or the collaboration level as a number. */
@Serializable internal data class VibeImportItem(
    val kind: String = "",
    val name: String = "",
    val state: String = "",
    val current: JsonElement = JsonNull,
    val next: JsonElement = JsonNull,
    val error: String = "",
)

@Serializable internal data class VibeSummary(
    val project: String = "",
    val conversation: String = "",
    val name: String = "",
    val agent: String = "",
    val status: String = "",
    val approvals: Int = 0,
    val reviews: Int = 0,
    val previousReviews: Int = 0,
    val applying: Int = 0,
    val applied: Int = 0,
    val originalChanged: Boolean = false,
    val total: Int = 0,
    val done: Int = 0,
    val time: Double? = null,
    val started: Double? = null,
) {
    // Older runners only report the total. Keep those reviews visible.
    val pendingReviews get() = (reviews - previousReviews - applying).coerceAtLeast(0)
}

@Serializable internal data class VibeConversation(
    val id: String = "",
    val name: String = "",
    val archived: Int = 0,
    val revision: Long = 0,
    val orchestrate: Int = 0,
    val status: String? = null,
    val profile: JsonElement = JsonNull,
    /** Unix seconds of the last completed response, if known to the runner. */
    val lastCompletedAt: Double? = null,
)

@Serializable internal data class VibeAgent(
    val agent: String = "",
    val active: Boolean = false,
    val version: String = "",
    val path: String = "",
    val installed: Boolean = false,
    val config: JsonObject? = null,
    val canInstall: Boolean = false,
    val token: String? = null,
    val installer: String? = null,
    val error: String? = null,
    val models: Map<String, List<String>> = emptyMap(),
) {
    val selectable get() = active && models.isNotEmpty()

    /** Every word has to appear in the name of the agent or the model. */
    fun modelsMatching(query: String): Map<String, List<String>> {
        val words = query.lowercase().split(' ').filter(String::isNotEmpty)
        return models.filterKeys { model -> "$agent ${agentName(agent)} $model".lowercase().let { name -> words.all { it in name } } }
    }
}

@Serializable internal data class VibePlan(
    val id: String = "",
    val role: String = "",
    val goal: String = "",
    val depends: List<String> = emptyList(),
    val paths: List<String> = emptyList(),
    val access: String = "",
    val target: String = "",
    val done: String = "",
    val turn: Int = 0,
)

@Serializable internal data class VibeTask(
    val id: String = "",
    val round: Int = 0,
    val stage: Int = 0,
    val access: String = "",
    val kind: String = "",
    val spec: VibePlan = VibePlan(),
    val profile: JsonElement = JsonNull,
    val origin: JsonElement = JsonNull,
    val status: String = "",
    val error: String = "",
    val files: List<String> = emptyList(),
    val cwd: String = "",
    val result: String = "",
    val wait: String = "",
    val skipped: String = "",
    val crew: Int = 0,
    val links: List<String> = emptyList(),
    val blocks: List<VibeBlock> = emptyList(),
)

@Serializable internal data class VibeEvent(
    val seq: Long = 0,
    val task: String = "",
    val kind: String = "",
    val body: String = "",
    val time: Double? = null,
    val agent: String = "",
    val model: String = "",
    val state: String = "",
    val project: String = "",
    val conversation: String = "",
    val conversationName: String = "",
    val truncated: Boolean = false,
)

@Serializable internal data class VibeMember(val role: String = "", val agent: String = "")

/** What agents tell each other. The message's agent is the sender. */
@Serializable internal data class VibeExchange(
    val peer: String = "",
    val name: String = "",
    val role: String = "",
    val done: String = "",
    val depends: List<String> = emptyList(),
    val turn: Int = 0,
    val members: List<VibeMember> = emptyList(),
    val excerpt: String = "",
    val question: String = "",
)

@Serializable internal data class VibeMessage(
    val seq: Long = 0,
    val role: String = "",
    val body: String = "",
    val agent: String = "",
    val model: String = "",
    val state: String = "",
    val time: Double? = null,
    val streaming: Boolean = false,
    val blocks: List<VibeBlock> = emptyList(),
    val links: List<String> = emptyList(),
    val task: String = "",
    val exchange: VibeExchange? = null,
) {
    val isUserAction: Boolean get() = state != "timeout" && when (role) {
        "user", "note", "aside", "answer", "approved", "declined" -> true
        else -> false
    }

    /** Who did it. Entries of older runners lack the model. */
    val author: String get() = listOf(agentName(agent), model).filter(String::isNotEmpty).joinToString(" · ")

    /** How far a tool is. Without a connection nobody knows whether it still runs. */
    fun toolState(connected: Boolean) = if (!connected && state in listOf("running", "waiting")) "" else state

    /** A side question or its answer, which the work never sees. */
    val isAside: Boolean get() = role == "aside" || role == "reply"

    /** What became of a message sent beside a request. Without a connection nobody knows whether it still waits. */
    fun delivery(connected: Boolean): String = when ("$role:$state") {
        "note:queued", "note:sending" -> if (connected) "vibe.note_queued" else ""
        "note:sent" -> "vibe.note_sent"
        "note:unsent" -> "vibe.note_unsent"
        "note:unsure" -> "vibe.note_unsure"
        "aside:queued", "aside:running" -> if (connected) "vibe.aside_running" else ""
        else -> ""
    }
}

/** The question of a message that starts with `/btw`, empty while it is still being typed. The core reads it the same way. */
internal fun asideQuestion(text: String): String? {
    val rest = text.trimStart().takeIf { it.startsWith("/btw") }?.drop(4) ?: return null
    return rest.trim().takeIf { rest.isEmpty() || rest.first().isWhitespace() }
}

@Serializable internal data class VibeChoice(
    val label: String,
    val description: String = "",
    val recommended: Boolean = false,
)

@Serializable internal data class VibeQuestionForm(
    val question: String,
    val header: String = "",
    val options: List<VibeChoice> = emptyList(),
    val multiple: Boolean = false,
    val custom: Boolean = false,
    val index: Int = 1,
    val total: Int = 1,
)

@Serializable internal data class VibeApproval(
    val id: String = "",
    val task: String = "",
    val kind: String = "",
    val body: String = "",
    val revision: Long = 0,
    val form: VibeQuestionForm? = null,
) {
    /** Something to agree with before the work goes on. It can also be sent back with changes. */
    val isPlan: Boolean get() = kind == "plan" || kind == "limit" || kind == "proposal"
}

@Serializable internal data class VibeChanges(
    val id: String = "",
    val task: String = "",
    val path: String = "",
    val status: String = "",
    val digest: String = "",
    val source: String = "",
    val base: String = "",
)

@Serializable internal data class VibeEntry(
    val name: String = "",
    val directory: Boolean = false,
)

@Serializable internal data class VibeDocument(
    val file: String = "",
    val text: String = "",
    val revision: String = "",
    val newline: String = "",
    val bom: Boolean = false,
    val editable: Boolean = false,
)

@Serializable internal data class VibeFileChange(
    val name: String = "",
    val status: String = "",
    val added: Int = 0,
    val removed: Int = 0,
)

@Serializable internal data class VibeDiffLine(
    val old: Int? = null,
    val new: Int? = null,
    val text: String = "",
    val kind: String = "",
)

@Serializable internal data class VibeDetail(
    val folder: String = "",
    val parent: String = "",
    val entries: List<VibeEntry> = emptyList(),
    val document: VibeDocument? = null,
    val git: Boolean = false,
    val base: String = "",
    val files: List<String> = emptyList(),
    val changes: List<VibeFileChange> = emptyList(),
    val modules: List<JsonElement> = emptyList(),
    val workspace: String = "",
    val target: String = "",
    val file: String = "",
    val digest: String = "",
    val lines: List<VibeDiffLine> = emptyList(),
    val text: String = "",
)

@Serializable internal data class VibeReviewComment(
    val workspace: String = "",
    val task: String = "",
    val file: String = "",
    val digest: String = "",
    val side: String = "",
    val start: Int = 0,
    val end: Int = 0,
    val context: String = "",
    val body: String = "",
)
