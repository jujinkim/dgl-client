package kim.jujin.dglc

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.DEFAULT_COMPOSER_HISTORY_LIMIT
import kim.jujin.dglc.core.TerminalInput
import kim.jujin.dglc.core.TerminalModifiers
import kim.jujin.dglc.core.composerHistoryRange
import kim.jujin.dglc.core.t
import kim.jujin.dglc.core.tr
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.json.*
import java.time.Instant

/** Native target identity, deliberately independent of grid/IME changes. */
fun inputTargetIdentity(raw: String): String {
    val target = Json.parseToJsonElement(raw).jsonObject
    val generation = target.getValue("generation").jsonObject
    return JsonArray(listOf(target.getValue("connection"), target.getValue("pane_id"),
        generation.getValue("connection"), generation.getValue("pane"))).toString()
}

/**
 * One clipboard paste into the target captured when its menu opened. It uses the composer's
 * limits and target checks, the acknowledged input queue, and is never retried.
 * Returns the error to show, or null after the queue accepted the text.
 */
suspend fun pasteTerminalText(client: ClientConnection, destination: InputTarget?, current: () -> Boolean, text: String,
    preparePaste: suspend (String) -> ByteArray): String? {
    if (text.isEmpty()) return t("input.clipboard_empty")
    if (text.encodeToByteArray().size > TerminalInput.MAX_BYTES) return t("input.too_large")
    fun matches() = destination != null && current() && destination == client.captureInputTarget()
    val changed = t("input.paste_cancelled_target_changed")
    if (!matches()) return changed
    return try {
        val bytes = preparePaste(text)
        when {
            bytes.isEmpty() || bytes.size > TerminalInput.MAX_BYTES -> t("input.too_large_with_paste")
            !matches() -> changed
            else -> client.sendInput(destination!!, bytes).error
        }
    } catch (_: TimeoutCancellationException) { t("input.prepare_timeout") }
    catch (cancelled: CancellationException) { throw cancelled }
    catch (cause: Exception) { cause.message ?: t("input.send_unconfirmed") }
}

/** Shared by all of one AppModel's connections. Completions may arrive on different threads. */
class ComposerHistory(limit: Int = DEFAULT_COMPOSER_HISTORY_LIMIT) {
    class Entry(val text: String, val savedAt: Instant)

    private val saved = MutableStateFlow<List<Entry>>(emptyList())
    val entries = saved.asStateFlow()
    private var capacity = limit.coerceIn(composerHistoryRange)

    @Synchronized fun setLimit(limit: Int) {
        capacity = limit.coerceIn(composerHistoryRange)
        if (saved.value.size > capacity) saved.value = saved.value.take(capacity)
    }

    @Synchronized fun save(text: String, now: Instant = Instant.now()) {
        saved.value = (listOf(Entry(text, now)) + saved.value.filterNot { it.text == text }).take(capacity)
    }

    @Synchronized fun remove(entry: Entry) { saved.value = saved.value - entry }
    @Synchronized fun clear() { saved.value = emptyList() }
}

/** Connection-owned, memory only. Neither saved-state Bundles nor settings contain drafts. */
class TextComposer(private val client: ClientConnection, parent: CoroutineScope, val history: ComposerHistory = ComposerHistory()) {
    private val job = SupervisorJob(parent.coroutineContext[Job])
    private val scope = CoroutineScope(parent.coroutineContext + job)
    val value = MutableStateFlow(TextFieldValue())
    val opened = MutableStateFlow(false)
    val sending = MutableStateFlow(false)
    val error = MutableStateFlow<String?>(null)
    private var target: InputTarget? = null
    /** The session captured on open; the dialog shows it so the destination is never ambiguous. */
    val targetSession: String? get() = target?.session

    fun open() {
        if (!sending.value) target = client.captureInputTarget()
        opened.value = true
    }
    fun dismiss() {
        opened.value = false
        if (!sending.value) value.value = value.value.copy(composition = null)
    }
    fun edit(next: TextFieldValue) { if (!sending.value) { value.value = next; error.value = null } }

    fun saveAndClear() {
        val text = value.value.text
        if (sending.value || text.isBlank()) return
        history.save(text)
        edit(TextFieldValue())
    }

    fun insert(entry: ComposerHistory.Entry) {
        if (sending.value || entry !in history.entries.value) return
        val field = value.value
        val selection = field.selection
        val text = field.text.replaceRange(selection.min, selection.max, entry.text)
        edit(TextFieldValue(text, TextRange(selection.min + entry.text.length)))
    }

    @Synchronized fun send(current: () -> Boolean, preparePaste: suspend (String) -> ByteArray, enter: Boolean = false) {
        if (sending.value || !opened.value) return
        val text = value.value.text
        if (text.isEmpty()) { error.value = t("input.empty_text"); return }
        if (text.encodeToByteArray().size > TerminalInput.MAX_BYTES) { error.value = t("input.too_large"); return }
        val destination = target
        fun matches() = destination != null && current() && destination == client.captureInputTarget()
        if (!matches()) { error.value = t("input.send_cancelled_target_changed_draft_kept"); return }
        sending.value = true
        scope.launch {
            var textSent = false
            fun failure(message: String) = if (textSent && enter) tr(
                "input.enter_failed_after_text", message
            ) else message
            try {
                val bytes = preparePaste(text)
                require(bytes.isNotEmpty() && bytes.size <= TerminalInput.MAX_BYTES) { t("input.too_large_with_paste") }
                if (!matches()) {
                    error.value = t("input.send_cancelled_target_changed")
                } else {
                    val result = client.sendInput(destination!!, bytes)
                    error.value = result.error
                    if (result.error != null) return@launch
                    textSent = true
                    history.save(text)
                    if (enter) {
                        check(matches()) { t("input.cancelled_target_changed") }
                        val key = checkNotNull(client.encodeKeyboard("enter", null, TerminalModifiers(), false)) {
                            t("input.enter_unsupported")
                        }
                        val entered = client.sendInput(destination, key)
                        if (entered.error != null) {
                            error.value = failure(entered.error)
                            return@launch
                        }
                    }
                    value.value = TextFieldValue(); opened.value = false
                }
            } catch (_: TimeoutCancellationException) { error.value = failure(t("input.prepare_timeout_draft_kept")) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (cause: Exception) { error.value = failure(cause.message ?: t("input.send_unconfirmed_draft_kept")) }
            finally { sending.value = false }
        }
    }
    fun close() { job.cancel(); value.value = TextFieldValue(); opened.value = false; target = null }
}
