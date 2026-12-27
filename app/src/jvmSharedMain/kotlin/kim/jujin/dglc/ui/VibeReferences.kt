package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kim.jujin.dglc.core.t
import kotlinx.serialization.json.JsonPrimitive

internal fun TextFieldValue.insertDraft(value: String, range: TextRange = selection): TextFieldValue {
    val end = if (value.endsWith(' ') && text.getOrNull(range.max) == ' ') range.max + 1 else range.max
    val result = text.replaceRange(range.min, end, value)
    return TextFieldValue(result, TextRange(range.min + value.length))
}

private fun reference(name: String): String {
    val quoted = name.any { it.isWhitespace() || it in "\"#@" }
    return if (quoted) "@${JsonPrimitive(name)}" else "@$name"
}

internal fun VibeMemory.attachLines(chatKey: String, buffer: VibeBuffer, code: Boolean): Boolean {
    val source = buffer.editor.value
    val range = source.selection
    if (chatKey != key || current !== buffer || source.composition != null || (code && range.collapsed)) return false
    val first = 1 + source.text.take(range.min).count { it == '\n' }
    val selected = source.text.substring(range.min, range.max)
    val last = first + selected.removeSuffix("\n").count { it == '\n' }
    return attach(buildString {
        append(reference(buffer.base.file))
        append("#L$first")
        if (last > first) append("-L$last")
        if (code) {
            append('\n')
            append(selected)
            if (!selected.endsWith('\n')) append('\n')
        } else append(' ')
    })
}

internal data class ReferenceSearch(
    val key: String,
    val range: TextRange,
    val query: String,
    val id: String? = null,
    val index: Int = 0,
    val restore: TextFieldValue? = null,
)

private fun Char.boundary() = isWhitespace() || this in "([{"

private fun TextFieldValue.token(key: String): ReferenceSearch? {
    if (!selection.collapsed || composition != null) return null
    val end = selection.start
    val start = text.lastIndexOf('@', end - 1)
    if (start < 0 || (start > 0 && !text[start - 1].boundary())) return null
    val raw = text.substring(start + 1, end)
    val query = raw.removePrefix("\"")
    if (query.length > 4096 || query.any { it in "\"\n\r\t" } ||
        (!raw.startsWith('"') && ('#' in query || query.any(Char::isWhitespace)))) return null
    return ReferenceSearch(key, TextRange(start, end), query)
}

internal fun VibeMemory.editDraft(chatKey: String, value: TextFieldValue) {
    if (chatKey != key || pending != null) return
    drafts[chatKey] = value
    // Leave composition and its selection entirely to the input method.
    if (value.composition != null) return
    val next = value.token(chatKey)
    val old = reference
    reference = when {
        next == null || old == null || old.key != chatKey || next.range.start != old.range.start -> next
        next.range == old.range && next.query == old.query -> old
        else -> next.copy(id = old.id)
    }
}

internal fun VibeMemory.startReference(): Boolean {
    val old = drafts[key] ?: TextFieldValue()
    if (old.composition != null || pending != null) return false
    if (old.token(key) != null) editDraft(key, old)
    else {
        val marker = if (old.text.getOrNull(old.selection.min - 1)?.boundary() == false) " @" else "@"
        editDraft(key, old.insertDraft(marker))
        reference = reference?.copy(restore = old)
    }
    return true
}

private fun VibeMemory.currentSearch(search: ReferenceSearch): TextFieldValue? {
    if (reference !== search || search.key != key || pending != null) return null
    val draft = drafts[key] ?: return null
    val active = draft.token(key) ?: return null
    return draft.takeIf { active.query == search.query && active.range == search.range }
}

internal fun VibeMemory.cancelReference(search: ReferenceSearch): Boolean {
    currentSearch(search) ?: return false
    search.restore?.let { drafts[key] = it }
    reference = null
    return true
}

internal fun VibeMemory.pickReference(search: ReferenceSearch, path: String): Boolean {
    val draft = currentSearch(search) ?: return false
    val result = overview.references ?: return false
    if (!overview.connected || result.id != search.id || result.loading || result.failed ||
        path !in result.paths || !path.contains(search.query, ignoreCase = true)) return false
    drafts[key] = draft.insertDraft(reference(path) + " ", search.range)
    reference = null
    return true
}

private fun VibeMemory.readReferences(search: ReferenceSearch) {
    val state = overview
    if (currentSearch(search) == null || search.id != null || state.busy || !state.connected || !state.installed) return
    val client = source(host) ?: return
    // Never serialize a query or use the mutation queue for autocomplete.
    val id = runCatching { client.vibeRequest(state.version, command("references").toString()) }.getOrNull()
    reference = search.copy(id = id.orEmpty())
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable internal fun VibeMemory.DraftField(
    focus: FocusRequester, inline: Boolean, short: Boolean, primary: @Composable () -> Unit,
) {
    val chatKey = key
    val draft = drafts[chatKey] ?: TextFieldValue()
    val search = reference?.takeIf { it.key == chatKey && pending == null && draft.composition == null }
    val state = overview
    LaunchedEffect(search, state.busy, state.connected, state.installed, clients[host]) {
        if (search != null) readReferences(search)
    }
    val result = state.references?.takeIf { it.id == search?.id }
    val paths = remember(result, search?.query) {
        if (search == null || result == null || result.failed || result.loading) emptyList()
        else result.paths.filter { it.contains(search.query, ignoreCase = true) }
    }
    fun act(key: Key): Boolean {
        if (search == null || reference !== search) return false
        if (key == Key.Escape) return cancelReference(search)
        val path = paths.getOrNull(search.index) ?: return false
        when (key) {
            Key.DirectionUp, Key.DirectionDown -> {
                val step = if (key == Key.DirectionUp) paths.size - 1 else 1
                reference = search.copy(index = (search.index + step) % paths.size)
            }
            Key.Enter, Key.NumPadEnter, Key.Tab -> return pickReference(search, path)
            else -> return false
        }
        return true
    }
    fun handle(event: KeyEvent): Boolean =
        event.type == KeyEventType.KeyDown && !event.isCtrlPressed && !event.isShiftPressed &&
            !event.isAltPressed && !event.isMetaPressed && act(event.key)
    VibeBack(search != null) { act(Key.Escape) }
    if (search != null && !inline) {
        if (result?.truncated == true) VLabel(t("vibe.reference_partial"), Modifier.padding(horizontal = 8.dp))
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            val path = paths.getOrNull(search.index)
            if (path != null) {
                VIcon(UiIcons.arrowUp, t("vibe.previous")) { act(Key.DirectionUp) }
                VIcon(UiIcons.arrowDown, t("vibe.forward")) { act(Key.DirectionDown) }
                key(path) {
                    VAction(path, true, Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                        if (act(Key.Enter)) focus.requestFocus()
                    }
                }
                VLabel("${search.index + 1}/${paths.size}")
            } else {
                val status = when {
                    search.id == "" || result?.failed == true -> t("vibe.stale")
                    result == null || result.loading -> "…"
                    else -> t("vibe.reference_empty")
                }
                VLabel(status, Modifier.weight(1f).padding(horizontal = 8.dp))
            }
            VAction(t("vibe.cancel")) { if (act(Key.Escape)) focus.requestFocus() }
        }
    }
    // A hardware Enter can be converted to commitText("\n") by the IME before
    // onPreviewKeyEvent. During composition, search is null and all keys pass through.
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
        OutlinedTextField(draft, { next ->
            // Software keyboards may submit a newline without a key event.
            val enter = search != null && next.text.length == draft.text.length + 1 && next == draft.insertDraft("\n")
            if (!enter || !act(Key.Enter)) editDraft(chatKey, next)
        },
            Modifier.weight(1f).background(MaterialTheme.colorScheme.surfaceContainerLowest).focusRequester(focus)
                .onPreInterceptKeyBeforeSoftKeyboard(::handle).onPreviewKeyEvent(::handle),
            colors = OutlinedTextFieldDefaults.colors(focusedBorderColor=androidx.compose.ui.graphics.Color.Transparent,
                unfocusedBorderColor=androidx.compose.ui.graphics.Color.Transparent),
            maxLines = if (short) 1 else 4, placeholder = { Text(t("vibe.message"), fontSize = 14.sp) })
        if (inline) {
            if (search != null) {
                paths.getOrNull(search.index)?.let { path ->
                    VAction(path, true, Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                        if (act(Key.Enter)) focus.requestFocus()
                    }
                    VIcon(UiIcons.arrowDown, t("vibe.forward")) { act(Key.DirectionDown) }
                }
                VAction(t("vibe.cancel")) { if (act(Key.Escape)) focus.requestFocus() }
            }
            primary()
        }
    }
}
