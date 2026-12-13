package kim.jujin.dglc

import androidx.compose.runtime.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.t

/** Owned by the SFTP tab, including while its composable is not visible. */
class TextFileEditor(val path: String, initial: String) {
    companion object {
        // The core also checks the encoded size including the original BOM and line endings.
        const val MAX_BYTES = 256 * 1024
    }
    private var saved by mutableStateOf(initial)
    var value by mutableStateOf(TextFieldValue(initial))
        private set
    var saving by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
    var wrap by mutableStateOf(true)
    var searching by mutableStateOf(false)
    var query by mutableStateOf("")
    var replacement by mutableStateOf("")
    val dirty get() = value.text != saved
    private val past = ArrayDeque<TextFieldValue>()
    private val future = ArrayDeque<TextFieldValue>()
    var canUndo by mutableStateOf(false)
        private set
    var canRedo by mutableStateOf(false)
        private set

    fun change(next: TextFieldValue) {
        if (saving) return
        if (next.text == value.text) {
            value = next
            return
        }
        val start = value.selection.min
        val end = value.selection.max
        val newline = next.composition == null && next.text.length == value.text.length - (end - start) + 1 &&
            next.text[start] == '\n' && next.text.regionMatches(0, value.text, 0, start) &&
            next.text.regionMatches(start + 1, value.text, end, value.text.length - end)
        val indent = if (newline) value.text.substring(value.text.lastIndexOf('\n', start - 1) + 1, start)
            .takeWhile { it == ' ' || it == '\t' } else ""
        val edited = if (indent.isEmpty()) next else TextFieldValue(
            next.text.replaceRange(start + 1, start + 1, indent), TextRange(start + 1 + indent.length))
        if (edited.text.length > MAX_BYTES ||
            (edited.text.length > MAX_BYTES / 3 && edited.text.encodeToByteArray().size > MAX_BYTES)) {
            error = t("editor.unsupported")
            return
        }
        if (value.composition == null) {
            if (past.size >= 32) past.removeFirst()
            past.addLast(value)
        }
        future.clear()
        update(edited)
    }

    private fun update(next: TextFieldValue) {
        value = next
        canUndo = past.isNotEmpty()
        canRedo = future.isNotEmpty()
        error = null
    }

    fun history(redo: Boolean) {
        val from = if (redo) future else past
        if (saving || from.isEmpty()) return
        (if (redo) past else future).addLast(value.copy(composition = null))
        update(from.removeLast())
    }

    fun find() {
        if (query.isEmpty()) return
        val text = value.text
        val offset = text.indexOf(query, value.selection.max).takeIf { it >= 0 } ?: text.indexOf(query)
        if (offset < 0) {
            error = t("editor.no_match")
            return
        }
        error = null
        value = TextFieldValue(text, TextRange(offset, offset + query.length))
    }

    fun replace(all: Boolean) {
        if (saving || query.isEmpty()) return
        val text = value.text
        if (all) {
            if (!text.contains(query)) return find()
            val result = StringBuilder()
            var start = 0
            while (true) {
                val index = text.indexOf(query, start)
                if (index < 0) break
                if (result.length + index - start + replacement.length > MAX_BYTES) {
                    error = t("editor.unsupported")
                    return
                }
                result.append(text, start, index).append(replacement)
                start = index + query.length
            }
            change(TextFieldValue(result.append(text, start, text.length).toString()))
        } else {
            val range = value.selection
            if (text.substring(range.min, range.max) != query) return find()
            change(TextFieldValue(text.replaceRange(range.min, range.max, replacement), TextRange(range.min + replacement.length)))
        }
    }

    fun beginSave(): String? {
        if (saving || !dirty) return null
        if (value.composition != null) value = value.copy(composition = null)
        saving = true
        error = null
        return value.text
    }

    fun finishSave(failure: String?) {
        if (failure == null) saved = value.text
        saving = false
        error = failure
    }
}
