package kim.jujin.dglc.ui

import androidx.compose.runtime.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.t
import kim.jujin.dglc.storage.ProtectedTexts
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.conflate
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** What an unsent request consists of. An unfinished IME composition is plain text once it is restored. */
@Serializable internal data class SavedDraft(
    val text: String = "",
    val start: Int = 0,
    val end: Int = 0,
    val initial: JsonObject? = null,
    val plan: Boolean = false,
) {
    fun field() = TextFieldValue(text, TextRange(start.coerceIn(0, text.length), end.coerceIn(0, text.length)))
}

/**
 * An opt-in copy of the drafts on this device, off until the user turns it on. The sealed file is the option itself:
 * it exists only while the option is on, so neither the synced settings nor a backup knows about it.
 * Without device protection the option is not offered. There is no plain fallback.
 */
internal class VibeDraftStore(private val texts: ProtectedTexts?, private val view: VibeMemory,
                              private val hosts: () -> Set<String>) {
    val available get() = texts != null
    var enabled by mutableStateOf(runCatching { texts?.contains(FILE) }.getOrNull() == true)
        private set
    private var saved: Map<String, SavedDraft>? = null
    private var restored = false
    private var reported = false
    /** Why the copy could not be read or written. It never contains what was typed. */
    var problem by mutableStateOf("")
        private set
    private fun report(key: String) {
        problem = t(key)
        view.warning = problem
    }

    private fun knownDrafts(drafts: Map<String, SavedDraft>): Map<String, SavedDraft> {
        val known = hosts()
        return drafts.filterKeys { isNewChatKey(it) && it.substringBefore(':') in known }
    }
    private fun contents() = knownDrafts(view.savedDrafts())

    /** Never replaces a draft that is already in memory. */
    @Synchronized fun restore(): Boolean {
        if (!enabled || restored) return true
        val loaded = runCatching { json.decodeFromString<Map<String, SavedDraft>>(texts?.readText(FILE) ?: "{}") }.getOrNull()
        if (loaded == null) {
            if (view.editsBeforeRestore == null) view.editsBeforeRestore = emptySet()
            report("vibe.draft_restore_failed")
            return false
        }
        restored = true
        saved = loaded
        view.restoreDrafts(knownDrafts(loaded))
        problem = ""
        return true
    }

    @Synchronized fun save() {
        if (!enabled) return
        // A temporarily unavailable key must not cost drafts from other projects.
        if (!restore()) return
        val next = contents()
        if (next == saved) return
        runCatching { checkNotNull(texts).writeText(FILE, json.encodeToString(next)) }.onSuccess {
            saved = next
            restored = true
            reported = false
            problem = ""
        }.onFailure {
            if (!reported) report("vibe.draft_save_failed")
            reported = true
        }
    }

    /** Turning it off removes the copy. The drafts in memory stay as they are. */
    @Synchronized fun turn(on: Boolean) {
        val target = texts ?: return
        if (on == enabled) return
        runCatching {
            if (on) contents().let { target.writeText(FILE, json.encodeToString(it)); saved = it }
            else { target.deleteText(FILE); saved = null }
            view.editsBeforeRestore = null
            restored = on
            reported = false
            enabled = on
            problem = ""
        }.onFailure { report(if (on) "vibe.draft_save_failed" else "vibe.draft_clear_failed") }
    }

    /** At most one write a second while typing. The app also saves when it leaves the screen. */
    suspend fun follow() = snapshotFlow { if (enabled) contents() else null }.conflate().collect {
        save()
        delay(1000)
    }

    private companion object {
        const val FILE = "vibe-drafts"
        val json = Json { ignoreUnknownKeys = true }
    }
}

internal fun draftScope(host: String, project: String) = "$host:$project:"

// Only the empty conversation slot belongs to New chat. Reject malformed keys on restore too.
private val newChatKey = Regex("[^:]+:[^:]+:")
internal fun isNewChatKey(key: String) = newChatKey.matches(key)
