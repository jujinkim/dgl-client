package kim.jujin.dglc.core

import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.MapSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.*

@Serializable
data class HostProfile(
    val id: String, val alias: String, val hostname: String, val port: Int = 22,
    val username: String, val auth: AuthKind = AuthKind.Password,
    val credentialRef: String = id, val favorite: Boolean = false,
    val lastConnected: Long = 0, val lastSession: String? = null, val lastPane: String? = null,
) {
    init {
        require(id.matches(Regex("[a-zA-Z0-9-]{1,80}")))
        require(hostname.isNotBlank() && hostname.length <= 253 && hostname.none { it.isWhitespace() || it.code < 32 })
        require(port in 1..65535)
        require(username.isNotBlank() && username.length <= 128 && username.none { it.code < 32 })
        require(alias.isNotBlank() && alias.length <= 128)
    }
    val endpoint: String get() = "${hostname.lowercase()}:$port"
}

@Serializable enum class AuthKind { Password, PrivateKey }
// Deliberately not a data class: its generated toString must never expose secrets.
class Credential(val password: String = "", val privateKey: String = "", val passphrase: String = "") {
    override fun toString() = "Credential([redacted])"
}

const val DEFAULT_COMPOSER_HISTORY_LIMIT = 10
val composerHistoryRange = 1..50

private object ComposerHistoryLimitSerializer : KSerializer<Int> {
    override val descriptor = Int.serializer().descriptor
    override fun deserialize(decoder: Decoder) = decoder.decodeLong()
        .coerceIn(composerHistoryRange.first.toLong(), composerHistoryRange.last.toLong()).toInt()
    override fun serialize(encoder: Encoder, value: Int) = encoder.encodeInt(value.coerceIn(composerHistoryRange))
}

// Keep valid IDs (including future tools) without letting a malformed layout prevent startup.
private object SidebarOrderSerializer : JsonTransformingSerializer<Map<String, List<String>>>(
    MapSerializer(String.serializer(), ListSerializer(String.serializer()))
) {
    override fun transformDeserialize(element: JsonElement) = buildJsonObject {
        if (element is JsonObject) for ((rail, ids) in element) {
            if (ids is JsonArray) put(rail, JsonArray(ids.filter { it is JsonPrimitive && it.isString }))
        }
    }
}

@Serializable data class RecentProject(val id: String, val name: String)

@Serializable data class Preferences(
    val language: String = "system",
    val theme: String = "system", val fontSize: Int = 12, val scrollback: Int = 5000,
    /** Only the capacity is persisted locally. Text lives in the running app. */
    @Serializable(with = ComposerHistoryLimitSerializer::class)
    val composerHistoryLimit: Int = DEFAULT_COMPOSER_HISTORY_LIMIT,
    /** Installed monospace family; empty uses the platform default. Not synced: fonts differ by device. */
    val terminalFontFamily: String = "",
    /** Desktop idle pacing (system/always/off); unused on Android, kept for the shared settings format. */
    val desktopPowerSaving: String = "system",
    /** Linux app-drawn window frame (auto/always/never). Kept for the shared local settings format. */
    val linuxWindowDecorations: String = "auto",
    /** Desktop opt-in tmux paste buffer to clipboard copy; unused on Android, kept for the shared settings format. */
    val desktopTmuxBufferClipboard: Boolean = false,
    /** Desktop-only SFTP double-click limit in MiB, retained by the shared settings format. */
    val desktopSftpOpenLimitMb: UInt = 5u,
    /** Wheel/drag over a mouse-less alternate screen: auto (agent CLI panes), on, off. Mirrors Rust `ScrollAssist`. */
    val terminalScrollAssist: String = "auto",
    val mobilePaneToolbarVisible: Boolean = true,
    val mobileShortcutBarTwoRows: Boolean = true,
    val androidKeyboardMode: String = "auto",
    val androidInputCorrection: String = "off",
    val androidKeyboardAlwaysVisible: Boolean = false,
    /** A finished tap on the terminal opens the IME; off leaves only the keyboard button. Not synced. */
    val androidKeyboardOnTouch: Boolean = true,
    val terminalShortcuts: List<TerminalShortcut> = TerminalShortcut.defaultShortcuts,
    val agentLaunch: Map<LaunchAgent, AgentLaunch> = emptyMap(),
    val volumeKeysEnabled: Boolean = false,
    val agentNotifications: AgentNotificationSettings = AgentNotificationSettings(),
    /** Where and which agent status parts are shown. Not synced. */
    val agentStatus: AgentStatusSettings = AgentStatusSettings(),
    val volumeUp: VolumeBinding = VolumeBinding(),
    val volumeDown: VolumeBinding = VolumeBinding(),
    val smoothTerminalTransitions: Boolean = false,
    val keepConnectionsInBackground: Boolean = true,
    val showAllHierarchy: Boolean = false,
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeMode: Boolean = false,
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeEnterSends: Boolean = false,
    /** Agents bypass permission checks for requests from this device; null until the first Vibe setup. Not synced. */
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeYolo: Boolean? = null,
    /** Providers whose Fast mode costs were accepted, by host. Not synced. */
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeFastConsent: Map<String, List<String>> = emptyMap(),
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeRecent: Map<String, List<RecentProject>> = emptyMap(),
    /** Projects removed from this device's list, including the label for offline restoration. */
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeHiddenProjects: Map<String, List<RecentProject>> = emptyMap(),
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeAuto: List<String> = emptyList(),
    /** Selected hosts only. Independent of Home polling and never synchronized. */
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val vibeRunnerAutoUpdate: Boolean = false,
    val accent: AccentSettings = AccentSettings(),
    /** Device-local icon IDs per wide Android sidebar. Missing rails use their built-in order. */
    @Serializable(with = SidebarOrderSerializer::class)
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val androidSidebarOrder: Map<String, List<String>> = emptyMap(),
) {
    val effectiveAndroidInputCorrection: String get() = when (androidInputCorrection) {
        "boundary", "edit" -> androidInputCorrection
        else -> "off"
    }
    val effectiveAndroidKeyboardMode: String get() = if (androidKeyboardAlwaysVisible) "resize"
        else androidKeyboardMode.takeIf { it in listOf("auto", "pan", "resize") } ?: "auto"
    /** Unknown stored values behave as `auto`, like Rust `ScrollAssist::from_preference`. */
    val effectiveTerminalScrollAssist: String get() = terminalScrollAssist.takeIf { it in listOf("auto", "on", "off") } ?: "auto"
}
@Serializable data class LocalState(val hosts: List<HostProfile> = emptyList(), val trust: Map<String, String> = emptyMap(), val preferences: Preferences = Preferences(),
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    val sessionPresets: Map<String, Map<String, String>> = emptyMap())

data class RemoteSession(val id: String, val name: String, val attached: Int)
data class RemoteWindow(val id: String, val session: String, val name: String, val active: Boolean, val layout: String, val index: Int = 0, val width: Int = 80, val height: Int = 24, val zoomed: Boolean = false, val visibleLayout: String = "")
data class RemotePane(val id: String, val window: String, val width: Int, val height: Int, val active: Boolean, val mode: String, val command: String, val title: String = "", val left: Int = 0, val top: Int = 0)
/**
 * The session a `new-session` request added: absent from [known], with the requested name.
 * A single new session also counts in case tmux stored another name.
 */
fun RemoteState.createdSession(known: Set<String>, name: String): String? {
    val added = sessions.filter { it.id !in known }
    return (added.firstOrNull { it.name == name } ?: added.singleOrNull())?.id
}
data class RemoteState(val sessions: List<RemoteSession> = emptyList(), val windows: List<RemoteWindow> = emptyList(), val panes: List<RemotePane> = emptyList())
/** A paused listing cannot establish that a saved name still belongs to its cached ID. */
fun RemoteState.forPresetList(presets: Map<String, String>, live: Boolean): RemoteState =
    if (live || presets.isEmpty()) this else copy(sessions = sessions.filterNot { it.name in presets })

data class Size(val columns: Int = 80, val rows: Int = 24) {
    init { require(columns in 1..65535 && rows in 1..65535) }
}
enum class Phase { Disconnected, Connecting, TrustRequired, Authenticating, Selecting, Restoring, Ready, Reconnecting, MissingSession, Failed, Shell }
enum class Failure { Network, Authentication, HostKey, Protocol, MissingSession, Storage }
data class ConnectionStatus(
    val phase: Phase = Phase.Disconnected,
    val message: String = t("common.disconnected"),
    val attempt: Int = 0,
    val canRetryNow: Boolean = false,
    val canStopRetrying: Boolean = false,
    val resizing: Boolean = false,
    val window: String? = null,
    val checking: Boolean = false,
    val recovering: Boolean = false,
    val retryExhausted: Boolean = false,
    val presenting: Boolean = false,
    /** While [presenting], the renderer keeps this tab's last frame visible instead of a curtain. */
    val presentingPreview: Boolean = false,
    val psmux: Boolean = false,
) {
    val acceptsInput get() = !checking && !recovering && !presenting && (phase == Phase.Ready || phase == Phase.Shell || (phase == Phase.Restoring && resizing && !canStopRetrying))
    val acceptsPointer get() = acceptsInput && !resizing
    val recoveryMessage get() = when {
        checking && !showsConnectionProgress -> t("connection.checking_connection")
        recovering -> if (phase in setOf(Phase.Failed, Phase.MissingSession, Phase.TrustRequired) ||
            (canRetryNow && !showsConnectionProgress)) message else t("connection.recovering_connection")
        checking -> t("connection.checking_connection")
        else -> null
    }
    val showsConnectionProgress get() = phase == Phase.Connecting || phase == Phase.Authenticating ||
        phase == Phase.Reconnecting || (phase == Phase.Restoring && canStopRetrying)
    /** Curtain states that explain themselves with [message] instead of the generic restore text. */
    val presentationNotice get() = canRetryNow ||
        phase in setOf(Phase.Failed, Phase.MissingSession, Phase.TrustRequired, Phase.Selecting)
    val presentationMessage get() = if (presentationNotice) message else t("terminal.restoring")
}
class UnknownHostKey(val endpoint: String, val fingerprint: String) : Exception(t("connection.host_key_trust_verification_required"))

interface CredentialStore {
    fun read(reference: String): Credential?
    fun write(reference: String, credential: Credential)
    fun delete(reference: String)
}

/** write completes only when bytes have been accepted by a bounded renderer queue. */
interface TerminalSurface {
    /**
     * Hide a switching window until all of its current panes have painted. With [preview] the
     * renderer freezes and keeps showing its last frame of the same window instead of a curtain.
     */
    suspend fun presentationPending(active: Boolean, preview: Boolean = false) {}
    /** Drop the frozen preview frame once the fresh window has been presented, or when unbinding. */
    suspend fun releasePresentationCache() {}
    /** Keep the last rendered window visible while a connection restores its panes. */
    suspend fun connectionRecovery(active: Boolean) {}
    suspend fun layout(remote: RemoteState, window: String?, pane: String?, inputTarget: String?) {}
    suspend fun outputPane(pane: String, target: String) {}
    suspend fun write(bytes: ByteArray)
    suspend fun reset(bytes: ByteArray)
    suspend fun resizeRemote(size: Size) {}
    suspend fun beginSnapshot() {}
    suspend fun endSnapshot() {}
    suspend fun cancelSnapshot() {}
    fun close()
}
