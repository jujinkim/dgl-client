package kim.jujin.dglc

import android.os.SystemClock
import android.util.Log
import kim.jujin.dglc.mobile.BuildConfig
import kim.jujin.dglc.ClientConnection
import kim.jujin.dglc.InputTarget
import kim.jujin.dglc.InputCompletion
import kim.jujin.dglc.inputTargetIdentity
import kim.jujin.dglc.InputRejections
import kim.jujin.dglc.nativeInputError
import uniffi.dgl_core.CoreException
import kim.jujin.dglc.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.serialization.json.*
import uniffi.dgl_core.NativeConnection
import uniffi.dgl_core.NativeOutputKind

/** The process runtime owns this adapter. Each WebView has its own output subscription. */
class RustClientConnection(
    override val host: HostProfile,
    private val credentials: CredentialStore,
    private val local: StateFlow<LocalState>,
    private val updateLocal: ((LocalState) -> LocalState) -> Unit,
) : ClientConnection {
    override fun vibeOverview(after: Long, summary: Boolean): String? = native?.vibeOverview(after.toULong(), summary)
    override fun vibePreview(project: String, conversation: String, after: Long): String? =
        native?.vibePreview(project, conversation, after.toULong())
    override fun vibeRequest(version: Long, command: String): String = try {
        native?.vibeRequest(version.toULong(), command) ?: throw VibeRequestRejected("Closed")
    } catch (failure: CoreException.Failure) {
        throw VibeRequestRejected(failure.code, failure)
    }
    override val agents = MutableStateFlow(AgentSnapshot())
    override val agentSetup = MutableStateFlow<String?>(null)
    override fun configureAgents(operation: String, token: String?, statusAgents: Set<String>, changeAgents: Set<String>) {
        agentSetup.value = null
        action(buildJsonObject {
            put("action", "agentSetup")
            put("operation", operation)
            token?.let { put("token", it) }
            putJsonArray("changeAgents") { changeAgents.forEach { add(it) } }
            putJsonArray("statusAgents") { statusAgents.forEach { add(it) } }
        })
    }
    override val refreshing = MutableStateFlow(false)
    @Volatile private var refreshRequest: ULong? = null
    override val status = MutableStateFlow(ConnectionStatus())
    override val remote = MutableStateFlow(RemoteState())
    override val sessionListing = MutableStateFlow<SessionListing?>(null)
    @Volatile override var sessionListFloor = uniffi.dgl_core.sessionListRevision().toLong()
        private set
    override val session = MutableStateFlow<String?>(null)
    override val pane = MutableStateFlow<String?>(null)
    override val trustRequest = MutableStateFlow<UnknownHostKey?>(null)
    override val notice = MutableStateFlow<String?>(null)
    override val inputNotice = SnackbarState()
    private val rejections = InputRejections()
    private var networkIssue = false
    private fun rejectInput(code: String) {
        val message = rejections.reject(code) ?: return
        val severity = when (code) {
            "Cancelled", "StaleGeneration", "NotReady", "InvalidArgument", "QueueFull" -> IssueSeverity.Caution
            else -> IssueSeverity.Warning
        }
        inputNotice.show(message, if (code == "InvalidArgument") SnackbarDuration.Normal else SnackbarDuration.Short,
            severity, pending = NoticeRecovery.Input.takeUnless { status.value.acceptsInput })
    }
    private fun inputCode(error: Exception) = (error as? CoreException.Failure)?.code ?: "Unknown"
    override val tmuxProblem = MutableStateFlow<TmuxProblem?>(null)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val json = Json { encodeDefaults = true; ignoreUnknownKeys = true }
    private var titleUpdatesEnabled = false
    @Synchronized override fun setTitleUpdatesEnabled(enabled: Boolean) {
        if (titleUpdatesEnabled == enabled) return
        titleUpdatesEnabled = enabled
        native?.setTitleUpdatesEnabled(enabled)
    }
    @Volatile private var native: NativeConnection? = null
    internal val vibeSource get() = native
    private var stateJob: Job? = null
    private var outputJob: Job? = null
    private var outputFailed = false
    private var outputRecoveryAttempted = false
    private var tmuxOutput = false
    private var snapshotRequest: ULong? = null
    private var subscription: ULong? = null
    @Volatile private var surface: TerminalSurface? = null
    @Volatile private var epoch = 0L
    @Volatile private var adapterGeneration = 0L
    private var nativeGeneration: Long? = null
    private var appliedSequence = -1L
    // Pollers share one parsed snapshot per native sequence instead of re-serializing it.
    private val stateLock = Any()
    private class CachedState(val owner: NativeConnection, val sequence: Long, val language: UiLanguage, val state: JsonObject)
    private var stateCache: CachedState? = null
    private var decodedState: JsonObject? = null
    private var decodedLanguage: UiLanguage? = null
    @Volatile private var observingAgents = false
    override val observedAgents: AgentSnapshot get() = if (observingAgents) agents.value else AgentSnapshot()
    override val generation: Long get() = adapterGeneration
    private var lastSession = host.lastSession
    private var lastPane = host.lastPane
    // applyState runs under the adapter lock; the recent target is saved after it is released.
    private var recentPending = false
    private val recentSaveLock = Any()
    private val resizes = TerminalResizeQueue()
    private val sizeClaims = TerminalSizeClaims()
    private val recovery = TerminalRecovery()
    private val presentation = TerminalPresentation()
    private val backgroundResume = BackgroundResume()
    // Both polling loops slow down while the connection is idle; requests wake them.
    private val cadence = PollCadence()
    private fun now() = SystemClock.elapsedRealtime()
    private fun wake() = cadence.wake(now())
    private var userStopped = false
    private val inputRequests = java.util.concurrent.ConcurrentHashMap.newKeySet<ULong>()
    private val inputCompletions = mutableMapOf<ULong, CompletableDeferred<InputCompletion>>()
    private val resumeRequests = mutableSetOf<ULong>()
    private class CreatedSession(val name: String, val known: Set<String>, val created: (String) -> Unit)
    private val presetRequests = mutableMapOf<ULong, CompletableDeferred<String?>>()
    private val createdSessions = mutableMapOf<ULong, CreatedSession>()
    @Volatile private var closed = false
    private val cleanup = mutableListOf<Job>()
    private fun trace(event: String) {
        if (BuildConfig.DEBUG) Log.d("DglResume", "t=${SystemClock.elapsedRealtime()} adapter=${System.identityHashCode(this)} epoch=$epoch generation=$adapterGeneration subscription=$subscription cycle=${recovery.cycle} $event")
    }
    private fun outputFailureMessage() = t("connection.restore_failed")
    /** Phases that move on by themselves; every other one waits for the user or for output. */
    private val unsettled = setOf(Phase.Connecting, Phase.Authenticating, Phase.Restoring, Phase.Reconnecting)

    @Synchronized override fun connect() {
        if (closed) return
        sessionListFloor = uniffi.dgl_core.sessionListRevision().toLong()
        val restoring = (native != null && status.value.phase != Phase.TrustRequired) || recovery.pending ||
            (surface != null && session.value != null)
        backgroundResume.cancel(); userStopped = false
        detach()
        if (restoring) recovery.begin()
        outputFailed = false
        outputRecoveryAttempted = false
        notice.value = null
        inputRequests.clear(); createdSessions.clear()
        val current = ++epoch
        ++adapterGeneration; nativeGeneration = null
        status.value = ConnectionStatus(Phase.Connecting, t("workspace.connecting_ssh"), recovering = recovery.pending)
        stateJob = scope.launch {
            try {
                val credential = credentials.read(host.credentialRef) ?: error("Storage")
                // A settings fingerprint counts only while its protected copy matches. A mismatch
                // is not downgraded to a first-connection prompt; the user removes the trust first.
                val trusted = host.verifiedFingerprint(credentials, local.value)
                val secret = buildJsonObject { put("password", credential.password); put("privateKey", credential.privateKey); put("passphrase", credential.passphrase) }.toString()
                val connection = NativeConnection(json.encodeToString(HostProfile.serializer(), host.copy(lastSession = lastSession, lastPane = lastPane)), secret, trusted)
                synchronized(this@RustClientConnection) {
                    if (current != epoch || closed) { connection.stop(); scope.launch { connection.shutdown(); connection.close() }; return@launch }
                    native = connection
                    connection.setTitleUpdatesEnabled(titleUpdatesEnabled)
                    resizes.reset()
                    submitResize(connection)
                    bindOutput()
                }
                var sequence = -1L
                val pace = cadence.Waiter(PollCadence.STATE_ACTIVE, PollCadence.IDLE)
                cadence.mark(now())
                while (isActive && current == epoch) {
                    var moved = false
                    if (connection.stateSequence().toLong() != sequence) {
                        moved = true
                        val state = stateOf(connection)
                        sequence = state.getValue("sequence").jsonPrimitive.long
                        synchronized(this@RustClientConnection) { if (current == epoch && !closed) applyState(state) }
                    }
                    val opened = mutableListOf<() -> Unit>()
                    json.parseToJsonElement(connection.completionsJson()).jsonArray.forEach { result ->
                        moved = true
                        val record = result.jsonObject
                        synchronized(this@RustClientConnection) {
                            if (current == epoch) {
                                val id = record["request_id"]?.jsonPrimitive?.content?.toULongOrNull()
                                if (id == refreshRequest) { refreshRequest = null; refreshing.value = false }
                                val code = record["error"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                                val resize = id != null && resizes.complete(id, code == null, System.nanoTime() / 1_000_000)
                                // The listing that includes the new session may not be applied yet.
                                id?.let { createdSessions.remove(it) }?.takeIf { code == null }?.let { made ->
                                    applyState(stateOf(connection))
                                    remote.value.createdSession(made.known, made.name)?.let { opened += { made.created(it) } }
                                }
                                val preset = presetRequests.remove(id)
                                if (preset != null) {
                                    applyState(stateOf(connection))
                                    if (code == null) preset.complete(record["value"]?.jsonPrimitive?.content)
                                    else preset.completeExceptionally(IllegalStateException(message(code)))
                                }
                                val completion = inputCompletions.remove(id)
                                val input = id?.let { inputRequests.remove(it) } == true
                                val resumed = id?.let { resumeRequests.remove(it) } == true
                                // A size claim's result is never shown. A focus claim that found no
                                // attached client waits for the next Ready state.
                                val claim = id?.let { sizeClaims.complete(it, code, status.value.phase) } == true
                                // Only a pointer report's resize race behind a claim stays silent.
                                val report = id?.let { sizeClaims.completeInput(it, code) } == true
                                if (resumed) trace("check-complete request=$id error=${code ?: "none"}")
                                if (id != null && id == snapshotRequest) {
                                    snapshotRequest = null
                                    if (code != null && status.value.phase in setOf(Phase.Ready, Phase.Shell, Phase.Restoring) && !status.value.showsConnectionProgress) {
                                        failOutput(connection, subscription, current)
                                        outputJob?.cancel()
                                        releaseOutput(connection, subscription, current)
                                    }
                                }
                                if (completion != null) completion.complete(InputCompletion(code?.let(::nativeInputError)))
                                // A silenced pointer report ends here: no rejection and no notice.
                                else if (code != null && input) { if (!report) rejectInput(code) }
                                // A lost transport already has a recovery notice. Only the viewport is retried.
                                else if (code != null && !resumed && !claim && preset == null &&
                                    !(resize && code == "Network") && code !in setOf("Cancelled", "StaleGeneration")
                                ) notice.value = message(code)
                            }
                        }
                    }
                    // The owner opens the session under its own lock, outside the adapter lock.
                    opened.forEach { it() }
                    val claim = synchronized(this@RustClientConnection) {
                        if (current == epoch && !closed && status.value.phase in setOf(Phase.Ready, Phase.Shell, Phase.Selecting, Phase.MissingSession)) submitResize(connection)
                        if (current == epoch && !closed) sizeClaims.ready(status.value.phase) else null
                    }
                    // The owner re-checks that this screen is still shown and focused, and takes
                    // its own lock first, so this runs outside the adapter lock.
                    claim?.invoke()
                    // Anything in flux keeps the frame rate; a settled connection idles.
                    val busy = moved || claim != null || synchronized(this@RustClientConnection) {
                        resizes.pending || status.value.let { it.checking || it.recovering || it.presenting || it.resizing || it.phase in unsettled }
                    }
                    if (busy) cadence.mark(now())
                    pace.wait(now())
                }
            } catch (e: CancellationException) { throw e }
            catch (_: TrustRecordMismatch) { synchronized(this@RustClientConnection) { if (current == epoch) { failInputs(); agents.value = AgentSnapshot(); status.value = ConnectionStatus(Phase.Failed, t("connection.trust_record_mismatch")) } } }
            catch (_: Exception) { synchronized(this@RustClientConnection) { if (current == epoch) { failInputs(); agents.value = AgentSnapshot(); status.value = ConnectionStatus(Phase.Failed, t("connection.open_failed")); native?.stop() } } }
        }
    }
    // The core localizes `derived.retry_message`, so a language change also needs a fresh snapshot.
    private fun stateOf(c: NativeConnection): JsonObject = synchronized(stateLock) {
        val sequence = c.stateSequence().toLong()
        val language = I18n.language
        stateCache?.let { if (it.owner === c && it.sequence == sequence && it.language == language) return it.state }
        val state = json.parseToJsonElement(c.stateJson()).jsonObject
        stateCache = CachedState(c, state.getValue("sequence").jsonPrimitive.long, language, state)
        state
    }
    private fun applyState(s: JsonObject) {
        val sequence = s.getValue("sequence").jsonPrimitive.long
        // State and output pollers can finish out of order. Equal sequences still
        // need to re-evaluate render acknowledgements, older ones must not restart recovery.
        if (sequence < appliedSequence) return
        appliedSequence = sequence
        // Values decoded from the same snapshot and UI language are unchanged.
        val fresh = s !== decodedState || I18n.language != decodedLanguage
        decodedState = s; decodedLanguage = I18n.language
        s["generation"]?.jsonObject?.get("connection")?.jsonPrimitive?.longOrNull?.let { next ->
            val previous = nativeGeneration
            if (previous != null && previous > 0 && previous != next) {
                ++adapterGeneration
                trace("native-generation previous=$previous next=$next")
            }
            nativeGeneration = next
        }
        fun text(name: String) = s[name]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
        if (fresh) {
            agents.value = s["agents"]?.let { json.decodeFromJsonElement(AgentSnapshot.serializer(), it) } ?: AgentSnapshot()
            agentSetup.value = s["agent_setup"]?.takeUnless { it is JsonNull }?.toString()
        }
        val phase = when (text("phase")) { "Closed" -> Phase.Disconnected; else -> runCatching { Phase.valueOf(text("phase") ?: "Failed") }.getOrDefault(Phase.Failed) }
        val error = text("error")
        val retry = s["retry"]?.jsonObject
        val attempt = retry?.get("attempt")?.jsonPrimitive?.int ?: 0
        // Retry predicates come from the core; only Android's own output/presentation state is added here.
        val derived = s.getValue("derived").jsonObject
        fun derivedFlag(name: String) = derived.getValue(name).jsonPrimitive.boolean
        val checking = s["checking"]?.jsonPrimitive?.boolean == true
        val connecting = retry?.get("connecting")?.jsonPrimitive?.boolean == true
        val resizing = s["resizing"]?.jsonPrimitive?.boolean == true
        val targets = if (phase == Phase.Shell) native?.targetJson()?.let { mapOf("shell" to it) } ?: emptyMap()
            else s["render_targets"]?.jsonObject?.mapValues { it.value.toString() } ?: emptyMap()
        if (surface != null && (phase == Phase.Shell ||
                (phase in setOf(Phase.Ready, Phase.Restoring) && text("window") != null))) {
            val connection = s["generation"]?.jsonObject?.get("connection")
            presentation.observe("$connection:${text("session")}:${if (phase == Phase.Shell) "shell" else text("window")}")
        }
        val recovering = recovery.update(checking || outputFailed, phase, connecting, targets)
        if (!recovering && !outputFailed) outputRecoveryAttempted = false
        val outputRetry = outputFailed && phase in setOf(Phase.Ready, Phase.Shell, Phase.Restoring) && !connecting
        observingAgents = derivedFlag("observing_agents")
        val canStopRetrying = derivedFlag("reconnecting")
        val canRetryNow = outputRetry || derivedFlag("retry_available")
        val retryMessage = derived["retry_message"]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
        fun JsonObject.str(k: String) = getValue(k).jsonPrimitive.content
        val nextStatus = ConnectionStatus(phase, (if (outputRetry) outputFailureMessage() else null) ?: retryMessage ?: error?.let(::message) ?: when (phase) {
            Phase.Connecting -> t("workspace.connecting_ssh"); Phase.Authenticating -> t("connection.verifying_server"); Phase.TrustRequired -> t("connection.verify_host_key_fingerprint")
            Phase.Selecting -> t("workspace.select_or_create_session"); Phase.Restoring -> if (resizing) t("connection.connected_tmux") else t("terminal.restoring"); Phase.Ready -> t("connection.connected_tmux")
            Phase.Shell -> t("connection.plain_ssh_tmux_detection_failed"); Phase.Reconnecting -> t("connection.recovering_connection"); Phase.MissingSession -> t("connection.previous_session_deleted")
            else -> t("common.disconnect")
        }, attempt, canRetryNow, canStopRetrying, resizing, text("window"), checking, recovering,
            derivedFlag("retry_exhausted"), presenting = presentation.pending,
            presentingPreview = presentation.pending && presentation.preview,
            psmux = s["diagnostics"]?.jsonArray.orEmpty().any { it.jsonObject.str("stage") == "psmux" && it.jsonObject.str("outcome") == "found" })
        session.value = text("session"); pane.value = text("pane")?.takeUnless { it == "shell" }
        if (phase == Phase.Shell) tmuxOutput = false
        else if (phase in setOf(Phase.Ready, Phase.Restoring) && session.value != null) tmuxOutput = true
        if (fresh) {
            val r = s.getValue("remote").jsonObject
            remote.value = RemoteStateDecoder.json(r)
            trustRequest.value = if (phase == Phase.TrustRequired) text("fingerprint")?.let { UnknownHostKey(host.endpoint, it) } else null
            tmuxProblem.value = if (phase == Phase.Shell) {
                val probes = s.getValue("diagnostics").jsonArray.map { it.jsonObject }
                val version = probes.firstOrNull { it.str("stage") == "version" }
                val kind = when (version?.str("outcome")) {
                    "failed" -> TmuxProblemKind.ExecutionFailed
                    "invalid" -> TmuxProblemKind.InvalidVersion
                    "unsupported" -> TmuxProblemKind.UnsupportedVersion
                    else -> TmuxProblemKind.NotFound
                }
                fun JsonObject.optional(key: String) = get(key)?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                TmuxProblem(kind, TmuxDiagnostics(probes.filter { it.str("stage") != "version" }.map { probe ->
                    TmuxProbeAttempt(when (probe.str("stage")) { "direct" -> t("connection.ssh_default_path"); "login" -> t("connection.login_shell_path"); else -> t("connection.common_installation_paths") },
                        when (probe.str("outcome")) { "found" -> TmuxProbeOutcome.Found; "timeout" -> TmuxProbeOutcome.TimedOut; "failed" -> TmuxProbeOutcome.Failed; "invalid" -> TmuxProbeOutcome.InvalidResponse; else -> TmuxProbeOutcome.NotFound },
                        listOfNotNull(probe.optional("path")), probe.optional("exit_status")?.toIntOrNull())
                }, probes.firstNotNullOfOrNull { it.optional("path") }), version?.optional("version"), version?.optional("exit_status")?.toIntOrNull())
            } else null
        }
        // Publish readiness only after its matching target and trust details are visible.
        if (error == "Network" && derivedFlag("network_notice")) {
            if (!networkIssue) inputNotice.show(message(error), SnackbarDuration.Short, IssueSeverity.Warning, pending = NoticeRecovery.Network)
            networkIssue = true
        } else if (networkIssue && (phase in setOf(Phase.Ready, Phase.Shell, Phase.Selecting, Phase.MissingSession, Phase.TrustRequired, Phase.Disconnected)
                    || phase == Phase.Failed)) {
            networkIssue = false
            inputNotice.resolve(NoticeRecovery.Network)
        }
        if (nextStatus.acceptsInput || phase == Phase.Disconnected) inputNotice.resolve(NoticeRecovery.Input)
        rejections.status(nextStatus)
        if (status.value.checking != checking) trace("checking=$checking")
        if (status.value.acceptsInput != nextStatus.acceptsInput) trace("input-enabled=${nextStatus.acceptsInput}")
        status.value = nextStatus
        if (fresh) {
            val revision = s.getValue("session_list_revision").jsonPrimitive.long
            if (revision == 0L || phase !in setOf(Phase.Selecting, Phase.Ready, Phase.MissingSession)) {
                sessionListing.value = null
            } else if (sessionListing.value?.revision != revision) {
                sessionListing.value = SessionListing(revision, remote.value.sessions.mapTo(mutableSetOf()) { it.id })
            }
        }
        if (phase == Phase.Ready && (lastSession != session.value || lastPane != pane.value)) {
            lastSession = session.value; lastPane = pane.value
            if (!recentPending) { recentPending = true; scope.launch(NonCancellable) { saveRecent() } }
        }
    }
    // updateLocal takes the app model lock and writes settings to disk. The app model calls
    // connect() and title updates under its own lock, so this never runs under the adapter lock.
    private fun saveRecent() {
        // The save lock keeps writes ordered; each one publishes the latest target.
        synchronized(recentSaveLock) {
            val (recentSession, recentPane) = synchronized(this) {
                if (!recentPending) return
                recentPending = false
                lastSession to lastPane
            }
            try { updateLocal { old -> old.copy(hosts = old.hosts.map { if (it.id == host.id) it.copy(lastConnected = System.currentTimeMillis(), lastSession = recentSession, lastPane = recentPane) else it }) } }
            catch (_: Exception) { notice.value = t("connection.recent_save_failed") }
        }
    }
    @Synchronized private fun bindOutput() {
        val c = native ?: return
        val terminal = surface ?: return
        if (notice.value == outputFailureMessage()) notice.value = null
        val previous = outputJob
        previous?.cancel(); releaseOutput(c, subscription, epoch)
        val id = c.subscribe(); subscription = id
        outputFailed = false
        recovery.bind(id.toLong())
        presentation.bind(id.toLong())
        // Observe the current window now, so the renderer knows before its first frame whether
        // this is a reattachment to the window it presented last (keep that frame visible).
        applyState(stateOf(c))
        status.value = status.value.copy(presenting = true, presentingPreview = presentation.pending && presentation.preview)
        val current = epoch
        trace("output-bind")
        outputJob = launchTerminalOutput(scope, previous, consume = {
            val displayed = mutableMapOf<String, String>()
            var layoutSequence = ""
            var preserving: Boolean? = null
            var presentationApplied = true
            var previewApplied = synchronized(this@RustClientConnection) { presentation.preview }
            terminal.presentationPending(true, previewApplied)
            terminal.cancelSnapshot()
            val pace = cadence.Waiter(PollCadence.OUTPUT_ACTIVE, PollCadence.IDLE)
            cadence.mark(now())
            while (isActive && current == epoch) {
                val state = stateOf(c)
                synchronized(this@RustClientConnection) {
                    if (current == epoch && subscription == id) applyState(state)
                }
                val (pending, preview) = synchronized(this@RustClientConnection) { presentation.pending to presentation.preview }
                val presentationCycle = synchronized(this@RustClientConnection) { presentation.cycle }
                if (pending != presentationApplied || (pending && preview != previewApplied)) {
                    terminal.presentationPending(pending, preview)
                    presentationApplied = pending; previewApplied = preview
                }
                val preserve = synchronized(this@RustClientConnection) { recovery.pending } ||
                    state["phase"]?.jsonPrimitive?.content == "Reconnecting" ||
                    (state["phase"]?.jsonPrimitive?.content == "Restoring" &&
                        state["retry"]?.jsonObject?.get("connecting")?.jsonPrimitive?.boolean == true)
                if (preserving != preserve) {
                    // Capture before applying a new layout or clearing any pane.
                    terminal.connectionRecovery(preserve)
                    preserving = preserve
                }
                val cycle = synchronized(this@RustClientConnection) { recovery.cycle }
                val sequence = state.getValue("sequence").toString()
                if (sequence != layoutSequence) {
                    layoutSequence = sequence
                    cadence.mark(now())
                    fun text(key: String) = state[key]?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
                    // Recovery clears the native input target. Keep the last visible
                    // window underneath the dim until a replacement layout exists.
                    if (text("phase") in setOf("Ready", "Restoring", "Shell") &&
                        (text("phase") != "Restoring" || text("window") != null)) {
                        terminal.layout(RemoteStateDecoder.json(state.getValue("remote").jsonObject), text("window"), text("pane"), c.targetJson())
                    }
                    if (text("phase") !in setOf("Ready", "Restoring", "Shell")) {
                        displayed.clear()
                    }
                }
                val event = c.pollOutput(id)
                if (event == null) {
                    synchronized(this@RustClientConnection) {
                        if (current == epoch && subscription == id && state["checking"]?.jsonPrimitive?.boolean != true) {
                            applyState(stateOf(c))
                        }
                    }
                    val presented = presentIfReady(c, terminal, id, current)
                    if (presented) presentationApplied = false
                    if (presented || pending || preserve || state["checking"]?.jsonPrimitive?.boolean == true) cadence.mark(now())
                    pace.wait(now()); continue
                }
                cadence.mark(now())
                if (current == epoch && subscription == id && surface === terminal && c.acceptsOutput(event.targetJson)) {
                    val target = json.parseToJsonElement(event.targetJson).jsonObject.getValue("pane_id").jsonPrimitive.content
                    terminal.outputPane(target, event.targetJson)
                    when (event.kind) {
                        NativeOutputKind.RESIZE -> {
                            val shellRecovery = target == "shell" && synchronized(this@RustClientConnection) { recovery.pending || presentation.pending }
                            if (shellRecovery || (displayed[target] != null && displayed[target] != event.targetJson)) terminal.beginSnapshot()
                            // A shell resize can supersede its initial Reset events before
                            // the renderer polls them. Render an empty new shell at the
                            // current generation rather than waiting for a discarded ResetEnd.
                            if (shellRecovery && displayed[target] == null) terminal.reset(byteArrayOf(27, 99))
                            terminal.resizeRemote(Size(event.columns.toInt(), event.rows.toInt()))
                            if (shellRecovery) {
                                terminal.endSnapshot(); displayed[target] = event.targetJson
                                synchronized(this@RustClientConnection) {
                                    if (current == epoch && subscription == id && c.acceptsOutput(event.targetJson)) {
                                        recovery.rendered(id.toLong(), cycle, target, event.targetJson)
                                        presentation.rendered(id.toLong(), presentationCycle, target, event.targetJson)
                                        trace("screen-ack cycle=$cycle")
                                        applyState(stateOf(c))
                                    }
                                }
                            }
                        }
                        NativeOutputKind.RESET_BEGIN -> {
                            terminal.beginSnapshot()
                            terminal.reset(event.bytes)
                        }
                        NativeOutputKind.RESET_CHUNK, NativeOutputKind.LIVE -> terminal.write(event.bytes)
                        NativeOutputKind.RESET_END -> {
                            terminal.endSnapshot(); displayed[target] = event.targetJson
                            synchronized(this@RustClientConnection) {
                                if (current == epoch && subscription == id && c.acceptsOutput(event.targetJson)) {
                                    recovery.rendered(id.toLong(), cycle, target, event.targetJson)
                                    presentation.rendered(id.toLong(), presentationCycle, target, event.targetJson)
                                    trace("screen-ack cycle=$cycle")
                                    applyState(stateOf(c))
                                }
                            }
                        }
                    }
                }
                // Payload stays charged until xterm confirms the pane's write callback.
                ensureActive()
                synchronized(this@RustClientConnection) {
                    if (current == epoch && subscription == id) {
                        c.acknowledge(id, event.sequence)
                        if (state["checking"]?.jsonPrimitive?.boolean != true) applyState(stateOf(c))
                    }
                }
                if (presentIfReady(c, terminal, id, current)) presentationApplied = false
            }
        }, failed = { error ->
            synchronized(this@RustClientConnection) {
                if (surface === terminal) {
                    trace("output-failed kind=${if (error is TimeoutCancellationException) "timeout" else "renderer"}")
                    failOutput(c, id, current)
                }
            }
        }, release = {
            synchronized(this@RustClientConnection) { releaseOutput(c, id, current) }
        }, cleanup = {
            // The successor joins this cleanup before touching the same WebView.
            // Cleanup never waits for an output ACK or delays native unsubscribe.
            runCatching {
                withTimeout(1_000) {
                    val preserve = synchronized(this@RustClientConnection) { surface === terminal && recovery.pending }
                    // Freeze the visible snapshot cache before cancelling it.
                    if (preserve) terminal.connectionRecovery(true)
                    terminal.releasePresentationCache()
                    terminal.cancelSnapshot()
                    if (!preserve) terminal.connectionRecovery(false)
                }
            }
        })
        try {
            snapshotRequest = c.submitAction(buildJsonObject { put("action", "snapshot") }.toString())
        } catch (_: Exception) {
            failOutput(c, id, current)
            outputJob?.cancel()
            releaseOutput(c, id, current)
        }
    }
    // All callers hold the adapter lock. Old cleanup must never clear a newer subscription.
    private fun releaseOutput(c: NativeConnection, id: ULong?, current: Long) {
        if (id == null || current != epoch || native !== c || subscription != id) return
        c.unsubscribe(id)
        subscription = null; snapshotRequest = null; recovery.unbind(); presentation.unbind()
        status.value = status.value.copy(presenting = false, presentingPreview = false)
        trace("output-release id=$id")
    }
    // Called under the adapter lock. State Ready alone says capture/enqueue is done,
    // not that every visible pane has rendered on this subscription/window cycle.
    private fun canPresent(c: NativeConnection, id: ULong, current: Long, cycle: Long): Boolean {
        if (current != epoch || native !== c || subscription != id || surface == null || !presentation.pending) return false
        val state = stateOf(c)
        applyState(state)
        val phase = status.value.phase
        val targets = if (phase == Phase.Shell) c.targetJson()?.let { mapOf("shell" to it) } ?: emptyMap()
            else state["render_targets"]?.jsonObject?.mapValues { it.value.toString() } ?: emptyMap()
        val remote = remote.value
        val window = remote.windows.firstOrNull { it.id == status.value.window }
        val visible = if (phase == Phase.Shell) setOf("shell") else remote.panes
            .filter { it.window == window?.id && (!window.zoomed || it.active) }.map { it.id }.toSet()
        return presentation.ready(id.toLong(), cycle, phase, visible, targets,
            snapshotRequest != null || outputFailed || status.value.checking)
    }
    private suspend fun presentIfReady(c: NativeConnection, terminal: TerminalSurface, id: ULong, current: Long): Boolean {
        val (cycle, preview) = synchronized(this) {
            val cycle = presentation.cycle
            if (!canPresent(c, id, current, cycle)) return false
            cycle to presentation.preview
        }
        terminal.presentationPending(false, preview)
        currentCoroutineContext().ensureActive()
        val presented = synchronized(this) {
            if (surface !== terminal || !canPresent(c, id, current, cycle)) false
            else {
                presentation.presented(id.toLong(), cycle)
                trace("window-presented cycle=$cycle")
                applyState(stateOf(c))
                true
            }
        }
        // Keep the frozen preview until presentation is confirmed; releasing it earlier and then
        // re-freezing on a lost race would capture a partially restored screen.
        if (!presented) terminal.presentationPending(true, preview) else terminal.releasePresentationCache()
        return presented
    }
    private fun failOutput(c: NativeConnection, id: ULong?, current: Long) {
        if (id == null || current != epoch || native !== c || subscription != id) return
        recovery.begin()
        outputFailed = true
        applyState(stateOf(c))
        notice.value = outputFailureMessage()
    }
    @Synchronized override fun bindSurface(value: TerminalSurface?) {
        if (surface === value) return
        wake()
        surface = value
        if (value != null) bindOutput()
        else { outputJob?.cancel(); native?.let { releaseOutput(it, subscription, epoch) } }
    }
    @Synchronized override fun unbindSurface(expected: TerminalSurface) { if (surface === expected) bindSurface(null) }
    override fun trust() {
        val request = trustRequest.value ?: return
        try {
            credentials.write(host.trustReference(), Credential(password = request.fingerprint))
            updateLocal { it.copy(trust = it.trust + (request.endpoint to request.fingerprint)) }
            trustRequest.value = null; connect()
        } catch (_: Exception) { notice.value = t("connection.host_key_save_failed"); disconnect() }
    }
    private fun action(value: JsonObject) { wake(); try { native?.submitAction(value.toString()) } catch (_: Exception) { notice.value = t("connection.request_unprocessable") } }
    @Synchronized override fun retryNow() {
        wake()
        backgroundResume.cancel(); userStopped = false
        val c = native
        if (c != null) applyState(stateOf(c))
        if (outputFailed && status.value.phase in setOf(Phase.Ready, Phase.Restoring, Phase.Shell) && !status.value.showsConnectionProgress) {
            if (status.value.phase == Phase.Shell) connect()
            else {
                outputRecoveryAttempted = false
                onResume()
            }
            return
        }
        action(buildJsonObject { put("action", "retryNow") })
    }
    @Synchronized override fun stopRetrying() {
        backgroundResume.cancel(); userStopped = true
        action(buildJsonObject { put("action", "stopRetrying") })
    }
    @Synchronized override fun suspendForBackground() {
        if (closed || backgroundResume.pending) return
        // Read the current native phase so an unpolled auth/host-key failure cannot
        // be turned into a fresh automatic connection by backgrounding the app.
        val state = native?.let { stateOf(it) }
        if (state != null) applyState(state)
        if (status.value.phase in setOf(Phase.Disconnected, Phase.Failed)) return
        val stopped = userStopped || state?.get("retry")?.jsonObject?.get("stopped")?.jsonPrimitive?.boolean == true
        backgroundResume.suspend(status.value.phase, stopped, session.value ?: lastSession, pane.value ?: lastPane)
        agents.value = AgentSnapshot(); ++epoch; ++adapterGeneration
        detach()
        status.value = ConnectionStatus()
    }
    @Synchronized override fun onResume() {
        wake()
        if (closed) return
        trace("resume")
        backgroundResume.take()?.let {
            lastSession = it.session; lastPane = it.pane
            connect()
            recovery.begin()
            status.value = status.value.copy(recovering = true)
            return
        }
        val c = native ?: return
        if (userStopped) return
        try {
            applyState(stateOf(c))
            val request = c.submitAction(buildJsonObject { put("action", "checkConnection") }.toString())
            resumeRequests.add(request)
            trace("check-submit request=$request")
            // Admission sets checking synchronously in Rust. Publish it in onStart,
            // before Compose draws the first foreground frame, without a timer.
            applyState(stateOf(c))
            if (outputFailed) {
                // Only tmux can reconstruct a lost screen. One automatic attempt,
                // then an explicit retry; auth/trust/stopped states stay untouched.
                if (!outputRecoveryAttempted && surface != null && tmuxOutput &&
                    (status.value.phase in setOf(Phase.Ready, Phase.Restoring, Phase.Reconnecting) ||
                        (status.value.checking && status.value.retryExhausted))) {
                    outputRecoveryAttempted = true
                    bindOutput()
                    applyState(stateOf(c))
                }
            } else if (surface != null && outputJob?.isActive != true) bindOutput()
        } catch (_: Exception) { notice.value = t("connection.request_unprocessable") }
    }
    override fun selectTarget(session: String, window: String?, pane: String?) {
        if (this.session.value == session && (pane == null || this.pane.value == pane) &&
            (window == null || status.value.window == window)) return
        if (this.session.value != session) sessionListFloor = uniffi.dgl_core.sessionListRevision().toLong()
        action(buildJsonObject {
        put("action", "selectTarget"); put("session", session)
        window?.let { put("window", it) }; pane?.let { put("pane", it) }
        })
    }
    override fun selectSession(id: String) {
        if (session.value != id) sessionListFloor = uniffi.dgl_core.sessionListRevision().toLong()
        action(buildJsonObject { put("action", "selectSession"); put("id", id) })
    }
    override fun selectPane(id: String) = action(buildJsonObject { put("action", "selectPane"); put("id", id) })
    @Synchronized private fun presetRequest(action: String, expectedGeneration: Long, arguments: Map<String, String>): CompletableDeferred<String?> {
        val result = CompletableDeferred<String?>()
        val connection = native
        val generation = nativeGeneration
        if (connection == null || generation == null || adapterGeneration != expectedGeneration) { result.complete(null); return result }
        wake()
        val payload = buildJsonObject {
            put("action", action); put("generation", generation)
            arguments.forEach { (key, value) -> put(key, value) }
        }
        try { presetRequests[connection.submitAction(payload.toString())] = result }
        catch (e: Exception) { result.completeExceptionally(e) }
        return result
    }
    override suspend fun presetDirectory(session: String, expectedGeneration: Long): String? =
        presetRequest("presetDirectory", expectedGeneration, mapOf("session" to session)).await()
    override suspend fun openPreset(name: String, directory: String, expectedGeneration: Long): String? =
        presetRequest("openPreset", expectedGeneration, mapOf("name" to name, "directory" to directory)).await()
    override fun createSession(name: String) = manage(TmuxCommand.newSession(name))
    @Synchronized override fun createSession(name: String, created: (String) -> Unit) {
        wake()
        val command = TmuxCommand.newSession(name)
        val c = native ?: return
        val known = remote.value.sessions.mapTo(mutableSetOf()) { it.id }
        try {
            val request = c.submitAction(buildJsonObject { put("action", "manage"); put("operation", command.operation) }.toString())
            createdSessions[request] = CreatedSession(name, known, created)
        } catch (_: Exception) { notice.value = t("connection.request_unprocessable") }
    }
    override fun manage(command: TmuxCommand) = action(buildJsonObject { put("action", "manage"); put("operation", command.operation) })
    @Synchronized override fun refresh() {
        if (refreshing.value) return
        wake()
        val c = native ?: return
        refreshing.value = true
        try { refreshRequest = c.submitAction(buildJsonObject { put("action", "refresh") }.toString()) }
        catch (_: Exception) { refreshing.value = false; notice.value = t("connection.session_list_failed") }
    }
    @Synchronized override fun restore() {
        if (outputFailed) retryNow() else action(buildJsonObject { put("action", "snapshot") })
    }
    @Synchronized override fun resize(value: Size) { if (!closed) { resizes.resize(value, System.nanoTime() / 1_000_000); wake() } }
    // Called only by the current connection's polling loop while holding the owner lock.
    // No timer can outlive detach(), and native completions bound us to one request in flight.
    private fun submitResize(connection: NativeConnection) {
        if (surface == null) return
        val now = System.nanoTime() / 1_000_000
        val value = resizes.next(now) ?: return
        try {
            val id = connection.submitAction(buildJsonObject {
                put("action", "resize"); put("columns", value.columns); put("rows", value.rows)
            }.toString())
            resizes.submitted(id, value, now)
        } catch (_: Exception) {
            // A full request queue must not tear down a healthy SSH connection.
            resizes.defer(now)
            notice.value = t("connection.resize_send_failed")
        }
    }
    /**
     * Focus claims always go out; input claims only after another client took the window.
     * Errors are never reported. A focus claim refused while connecting, reconnecting or
     * restoring keeps [deferred] for the next Ready state (an automatic reconnect attaches
     * without taking the window); shell, selection, Closed or a full queue drop it.
     */
    @Synchronized override fun claimSize(force: Boolean, deferred: (() -> Unit)?) {
        if (closed) return
        wake()
        val retry = deferred.takeIf { force }
        val c = native ?: return sizeClaims.refused("NotReady", status.value.phase, retry)
        if (!sizeClaims.shouldClaim(force) { stateOf(c)["displaced"]?.jsonPrimitive?.booleanOrNull == true }) return
        try {
            sizeClaims.submitted(c.submitAction(buildJsonObject { put("action", "claimSize"); put("force", force) }.toString()), retry)
        } catch (error: Exception) {
            // The core refuses by its own phase; the adapter's status may lag one poll behind.
            val phase = runCatching { Phase.valueOf(stateOf(c)["phase"]?.jsonPrimitive?.content ?: "") }.getOrDefault(status.value.phase)
            sizeClaims.refused(inputCode(error), phase, retry)
        }
    }
    // paneInput also carries the renderer's automatic replies, so its caller claims for user
    // input. input() and sendInput() are only user, CLI launcher, volume key or composer input.
    @Synchronized override fun paneInput(pane: String, target: String?, bytes: ByteArray) {
        wake()
        val c = native ?: return rejectInput("Closed")
        if (!status.value.acceptsInput) return rejectInput("NotReady")
        val current = c.targetJson() ?: return rejectInput("NotReady")
        if (target == null || inputTargetIdentity(target) != inputTargetIdentity(current) || json.parseToJsonElement(current).jsonObject["pane_id"]?.jsonPrimitive?.content != pane) return rejectInput("StaleGeneration")
        // A size-only change keeps the destination; submit against the latest grid generation.
        // The bridge claims before user input, so a pointer report may queue behind that claim:
        // when the claim changes the grid the core refuses the report, which is not an error.
        val behind = sizeClaims.behindClaim(bytes)
        try {
            val id = c.submitInput(current, bytes)
            inputRequests.add(id)
            if (behind) sizeClaims.reportSubmitted(id)
        } catch (error: Exception) {
            val code = inputCode(error)
            if (!(behind && TerminalSizeClaims.reportRace(code))) rejectInput(code)
        }
    }
    @Synchronized override fun inputBlocked() { if (!status.value.acceptsInput) rejectInput("NotReady") }
    @Synchronized override fun pointerInput(pane: String, target: String?, bytes: ByteArray) {
        if (!status.value.acceptsPointer || resizes.pending || target == null || native?.targetJson() != target) return
        paneInput(pane, target, bytes)
    }
    @Synchronized override fun focusPane(pane: String, target: String?) {
        if (status.value.acceptsPointer && !resizes.pending && target != null && native?.targetJson() == target) selectPane(pane)
    }
    @Synchronized override fun resizePane(pane: String, target: String?, size: Size) {
        if (!status.value.acceptsPointer || resizes.pending || target == null || native?.targetJson() != target) return
        action(buildJsonObject { put("action", "manage"); put("operation", buildJsonObject {
            put("op", "resizePaneTo"); put("target", pane); put("columns", size.columns); put("rows", size.rows)
        }) })
    }
    override fun encodeKeyboard(key: String, text: String?, modifiers: TerminalModifiers, applicationCursor: Boolean): ByteArray? =
        runCatching { uniffi.dgl_core.encodeTerminalInput(key, text, modifiers.control, modifiers.shift, modifiers.alt, applicationCursor) }.getOrNull()
    @Synchronized override fun input(bytes: ByteArray) { submitInput(bytes, null) }
    @Synchronized override fun inputAt(target: InputTarget, bytes: ByteArray) = submitInput(bytes, target)
    private fun submitInput(bytes: ByteArray, expected: InputTarget?): Boolean {
        wake()
        val c = native
        if (c == null || !status.value.acceptsInput) {
            rejectInput(if (c == null) "Closed" else "NotReady")
            return false
        }
        return try {
            val raw = c.targetJson()
            if (raw == null || (expected != null && expected != InputTarget(epoch, session.value, inputTargetIdentity(raw)))) {
                rejectInput(if (raw == null) "NotReady" else "StaleGeneration")
                false
            } else {
                claimSize(force = false)
                inputRequests.add(c.submitInput(raw, bytes))
                true
            }
        } catch (error: Exception) { rejectInput(inputCode(error)); false }
    }
    @Synchronized override fun captureInputTarget(): InputTarget? = native?.targetJson()?.let {
        InputTarget(epoch, session.value, inputTargetIdentity(it))
    }
    override suspend fun sendInput(target: InputTarget, bytes: ByteArray): InputCompletion = submitText(target, bytes).await()
    @Synchronized private fun submitText(target: InputTarget, bytes: ByteArray): CompletableDeferred<InputCompletion> {
        wake()
        val completion = CompletableDeferred<InputCompletion>()
        val c = native
        val raw = c?.targetJson()
        when {
            c == null || raw == null || target != InputTarget(epoch, session.value, inputTargetIdentity(raw)) ->
                completion.complete(InputCompletion(t("input.cancelled_target_changed")))
            !status.value.acceptsInput -> completion.complete(InputCompletion(t("connection.input_unavailable_draft_kept")))
            bytes.isEmpty() || bytes.size > TerminalInput.MAX_BYTES -> completion.complete(InputCompletion(t("input.rejected_size")))
            else -> try {
                // Use the latest size generation, then let the core validate again at dequeue.
                claimSize(force = false)
                inputCompletions[c.submitInput(raw, bytes)] = completion
            } catch (error: Exception) { completion.complete(InputCompletion(nativeInputError(inputCode(error)))) }
        }
        return completion
    }
    private fun failInputs() {
        presetRequests.values.forEach { it.complete(null) }
        presetRequests.clear()
        inputCompletions.values.forEach { it.complete(InputCompletion(t("connection.closed_before_send_confirmed"))) }
        inputCompletions.clear(); inputRequests.clear(); createdSessions.clear()
    }
    @Synchronized private fun detach() {
        failInputs()
        resumeRequests.clear()
        sizeClaims.reset()
        snapshotRequest = null
        resizes.reset()
        appliedSequence = -1L
        decodedState = null
        sessionListing.value = null
        observingAgents = false
        recovery.reset()
        presentation.unbind()
        refreshRequest = null; refreshing.value = false
        cleanup.removeAll { it.isCompleted }
        // Keep the last writer as the next bind's predecessor, even across a
        // native reconnect using the same WebView.
        val old = native; native = null; val state = stateJob; stateJob = null; val output = outputJob
        val id = subscription; subscription = null
        state?.cancel(); output?.cancel(); if (old != null) { id?.let(old::unsubscribe); old.stop(); cleanup += scope.launch(NonCancellable) { state?.join(); output?.join(); try { old.shutdown() } finally { old.close() } } }
    }
    @Synchronized override fun disconnect() { backgroundResume.cancel(); agents.value = AgentSnapshot(); ++epoch; ++adapterGeneration; detach()
        networkIssue = false
        inputNotice.resolve(NoticeRecovery.Network)
        inputNotice.resolve(NoticeRecovery.Input)
        status.value = ConnectionStatus()
    }
    @Synchronized override fun close() { if (closed) return; closed = true; sizeClaims.close(); disconnect(); surface = null; val pending = cleanup.toList(); scope.launch { pending.forEach { it.join() }; scope.cancel() } }

    private fun message(code: String) = when (code) {
        "HostKeyChanged" -> t("connection.host_key_changed")
        "Authentication" -> t("connection.auth_failed")
        "HostKeyUnknown" -> t("connection.verify_server_host_key")
        "Storage" -> t("connection.secure_storage_save_failed")
        "Network" -> t("connection.network_connection_lost")
        "MissingSession" -> t("connection.remote_session_deleted")
        "StaleGeneration", "Cancelled" -> t("connection.cancelled_target_changed")
        else -> tr("connection.request_failed", code)
    }
}
