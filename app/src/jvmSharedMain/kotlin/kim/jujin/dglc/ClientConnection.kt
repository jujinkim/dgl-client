package kim.jujin.dglc

import kim.jujin.dglc.core.*
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.MutableStateFlow

/** One completed host-wide inventory. Revisions order query starts across native connections. */
data class SessionListing(val revision: Long, val ids: Set<String>)

/** The core rejected the request before issuing a receipt. The code is independent of exception text. */
class VibeRequestRejected(val code: String, cause: Throwable? = null) : Exception(code, cause)

interface ClientConnection {
    fun vibeOverview(after: Long, summary: Boolean): String? = null
    fun vibePreview(project: String, conversation: String, after: Long): String? = null
    fun vibeRequest(version: Long, command: String): String? = null
    val sessionListing: StateFlow<SessionListing?>? get() = null
    /** Queries already in flight when the current tab target was requested. */
    val sessionListFloor: Long get() = 0

    /** Adapter lifetime generation; read-only and independent of terminal size changes. */
    val generation: Long get() = 0L
    val agents: MutableStateFlow<AgentSnapshot> get() = MutableStateFlow(AgentSnapshot())
    /** Snapshot the notification inbox may ingest: empty unless the core is observing agents. */
    val observedAgents: AgentSnapshot get() = agents.value
    val agentSetup: MutableStateFlow<String?> get() = MutableStateFlow(null)
    /** Mutations require explicit permission for each CLI in changeAgents. */
    fun configureAgents(operation: String, token: String? = null, statusAgents: Set<String> = emptySet(), changeAgents: Set<String> = emptySet()) {}
    val refreshing: MutableStateFlow<Boolean>
    val host: HostProfile
    val status: MutableStateFlow<ConnectionStatus>
    val remote: MutableStateFlow<RemoteState>
    val session: MutableStateFlow<String?>
    val pane: MutableStateFlow<String?>
    val trustRequest: MutableStateFlow<UnknownHostKey?>
    val notice: MutableStateFlow<String?>
    val inputNotice: SnackbarState
    val tmuxProblem: MutableStateFlow<TmuxProblem?>
    /** Fast title queries are enabled only while this connection is visible in the foreground. */
    fun setTitleUpdatesEnabled(enabled: Boolean) {}
    fun connect()
    /** Actual process background-to-foreground transition only; implementations coalesce checks and retain explicit user stops. */
    fun onResume() {}
    /** Background policy stop only; a later resume may reconnect this same tab once. */
    fun suspendForBackground() = disconnect()
    fun retryNow() = connect()
    fun stopRetrying() = disconnect()
    fun trust()
    fun selectTarget(session: String, window: String? = null, pane: String? = null)
    fun selectSession(id: String)
    fun selectPane(id: String)
    fun createSession(name: String)
    suspend fun presetDirectory(session: String, expectedGeneration: Long): String? = null
    suspend fun openPreset(name: String, directory: String, expectedGeneration: Long): String? = null
    /** Runs [created] with the new session's ID once the request succeeds; test doubles may ignore it. */
    fun createSession(name: String, created: (String) -> Unit) = createSession(name)
    fun manage(command: TmuxCommand)
    fun refresh()
    fun paneInput(pane: String, target: String?, bytes: ByteArray) { input(bytes) }
    fun inputBlocked() {}
    fun pointerInput(pane: String, target: String?, bytes: ByteArray) { if (status.value.acceptsPointer) paneInput(pane, target, bytes) }
    fun focusPane(pane: String, target: String?) { selectPane(pane) }
    fun resizePane(pane: String, target: String?, size: Size) {}
    /**
     * Makes the current tmux window follow this screen's size. [force] is a focus gain;
     * otherwise this is user input, which claims only after another client took the size.
     * Never reports an error; automatic terminal replies must not call it. A focus claim
     * refused while connecting, reconnecting or restoring runs [deferred] once, outside the
     * adapter lock, when the connection is next Ready (a newer focus claim replaces it), so
     * the owner can re-check focus and claim again.
     */
    fun claimSize(force: Boolean, deferred: (() -> Unit)? = null) {}
    /** Product adapters use the Rust encoder. Null means the legacy protocol cannot encode this input. */
    fun encodeKeyboard(key: String, text: String?, modifiers: TerminalModifiers, applicationCursor: Boolean): ByteArray? = null
    fun input(bytes: ByteArray)
    /** Run a launcher selection against the captured pane generation. */
    fun inputAt(target: InputTarget, bytes: ByteArray): Boolean {
        if (target != captureInputTarget()) return false
        input(bytes)
        return true
    }
    /** Identity excludes the size generation: opening the IME must not change the destination. */
    fun captureInputTarget(): InputTarget? = null
    /** Completes only when the existing input queue reports its result. Never retries. */
    suspend fun sendInput(target: InputTarget, bytes: ByteArray): InputCompletion =
        InputCompletion(t("connection.text_send_unsupported"))
    fun bindSurface(value: TerminalSurface?)
    fun unbindSurface(expected: TerminalSurface)
    fun resize(value: Size)
    fun restore()
    fun disconnect()
    fun close()
}

data class InputTarget(val epoch: Long, val session: String?, val identity: String)
data class InputCompletion(val error: String? = null)
