package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.key.*
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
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
    if (chatKey != key || loadingPage) return
    drafts[chatKey] = value
    pendingDrafts[host]?.let { sent ->
        if (sent.untouched && sent.key == chatKey && sent.value != value.text) pendingDrafts[host] = sent.copy(untouched = false)
    }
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
    if (old.composition != null || loadingPage) return false
    if (old.token(key) != null) editDraft(key, old)
    else {
        val marker = if (old.text.getOrNull(old.selection.min - 1)?.boundary() == false) " @" else "@"
        editDraft(key, old.insertDraft(marker))
        reference = reference?.copy(restore = old)
    }
    return true
}

private fun VibeMemory.currentSearch(search: ReferenceSearch): TextFieldValue? {
    if (reference !== search || search.key != key || loadingPage) return null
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

private fun VibeReferences?.pathsFor(search: ReferenceSearch?): List<String> {
    if (this == null || search == null || id != search.id || failed || loading) return emptyList()
    return paths.filter { it.contains(search.query, ignoreCase = true) }
}

// Accept a single newline at the selection, including an IME's final replacement
// of the composing span. A paste or an edit elsewhere stays a normal text edit.
internal fun TextFieldValue.beforeSoftEnter(next: TextFieldValue): TextFieldValue? {
    val newline = next.selection.start - 1
    if (next.composition != null || !next.selection.collapsed || next.text.getOrNull(newline) != '\n' ||
        next.text == text) return null
    val range = composition ?: selection
    val suffix = text.length - range.max
    if (newline < range.min || next.text.length != newline + 1 + suffix ||
        !next.text.regionMatches(0, text, 0, range.min) ||
        !next.text.regionMatches(newline + 1, text, range.max, suffix)) return null
    if (composition == null) return takeIf { newline == range.min }
    if (newline == range.min || newline > range.max ||
        next.text.substring(range.min, newline).any { it == '\n' || it == '\r' }) return null
    return TextFieldValue(next.text.removeRange(newline, newline + 1), TextRange(newline))
}

internal fun VibeMemory.draftEnter(
    chatKey: String, pressed: Key, enterSends: Boolean, shift: Boolean = false, shortcut: Boolean = false,
): Boolean {
    if (chatKey != key || (pressed != Key.Enter && pressed != Key.NumPadEnter)) return false
    val draft = drafts[chatKey] ?: TextFieldValue()
    if (draft.composition != null) return false
    if (loadingPage) return true
    if (shift) {
        editDraft(chatKey, draft.insertDraft("\n"))
        return true
    }
    if (!shortcut) {
        reference?.takeIf { it.key == chatKey }?.let { search ->
            val path = overview.references.pathsFor(search).getOrNull(search.index)
            if (path != null && pickReference(search, path)) return true
        }
        if (!enterSends) return false
    }
    send()
    return true
}

internal fun VibeMemory.inputDraft(chatKey: String, next: TextFieldValue, enterSends: Boolean) {
    if (chatKey != key || loadingPage) return
    val draft = drafts[chatKey] ?: TextFieldValue()
    val committed = draft.beforeSoftEnter(next)
    if (committed != null) {
        if (draft.composition != null) editDraft(chatKey, committed)
        if (draftEnter(chatKey, Key.Enter, enterSends)) return
    }
    editDraft(chatKey, next)
}

private fun VibeMemory.readReferences(search: ReferenceSearch) {
    val state = overview
    if (currentSearch(search) == null || search.id != null || state.busy || !state.connected || !state.installed) return
    val client = source(host) ?: return
    // Never serialize a query or use the mutation queue for autocomplete.
    val id = runCatching { client.vibeRequest(state.version, command("references").toString()) }.getOrNull()
    reference = search.copy(id = id.orEmpty())
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun EnterSendCheckbox(checked: Boolean, change: (Boolean) -> Unit, compact: Boolean) {
    val label = t("vibe.enter_send")
    TooltipBox(positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
        tooltip = { PlainTooltip { Text(t("vibe.enter_send_hint")) } }, state = rememberTooltipState(), focusable = false) {
        val toggle = Modifier.heightIn(min = VibeTarget).toggleable(checked, role = Role.Checkbox, onValueChange = change)
        if (compact) Column(toggle.width(88.dp), horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center) {
            AccentCheckbox(checked, onCheckedChange = null)
            Text(label, fontSize = 11.sp, lineHeight = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        } else Row(toggle.widthIn(max = 144.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
            AccentCheckbox(checked, onCheckedChange = null)
            Text(label, fontSize = 13.sp, lineHeight = 17.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable internal fun VibeMemory.DraftField(
    focus: FocusRequester, inline: Boolean, short: Boolean, narrow: Boolean,
    enterSends: Boolean, onEnterSendsChange: (Boolean) -> Unit,
    primary: @Composable () -> Unit, permission: @Composable () -> Unit,
    inlinePaths: Boolean, tools: @Composable RowScope.() -> Unit,
) {
    val chatKey = key
    val draft = drafts[chatKey] ?: TextFieldValue()
    val search = reference?.takeIf { it.key == chatKey && !loadingPage && draft.composition == null }
    val state = overview
    LaunchedEffect(search, state.busy, state.connected, state.installed, clients[host]) {
        if (search != null) readReferences(search)
    }
    val result = state.references?.takeIf { it.id == search?.id }
    val paths = remember(result, search?.query) { result.pathsFor(search) }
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
    // Both key routes and auto-repeat share the same press, even across a fast send receipt.
    val held = remember(chatKey) { mutableSetOf<Key>() }
    fun handle(event: KeyEvent): Boolean {
        val key = event.key
        if (event.type == KeyEventType.KeyUp) return held.remove(key)
        if (event.type != KeyEventType.KeyDown || event.isAltPressed) return false
        val shortcut = event.isCtrlPressed || event.isMetaPressed
        if (key != Key.Enter && key != Key.NumPadEnter)
            return !shortcut && !event.isShiftPressed && act(key)
        if (key in held) return true
        if (shortcut && event.isShiftPressed) return false
        if (!draftEnter(chatKey, key, enterSends, event.isShiftPressed, shortcut)) return false
        held.add(key)
        return true
    }
    @Composable fun suggestions() {
        if (search == null) return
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
    val expanded = draftExpanded
    @Composable fun editor(modifier: Modifier) {
        // Consume Shift+Enter before the IME can turn it into an unmodified commitText("\n").
        OutlinedTextField(draft, { next ->
            // A field losing focus publishes a collapsed selection during disposal.
            // Only the visible editor may move the caret or interpret a newline.
            if (expanded == draftExpanded) inputDraft(chatKey, next, enterSends)
            else if (draft.composition != null && next.composition == null && drafts[chatKey] == draft) {
                editDraft(chatKey, next.copy(selection = draft.selection))
            }
        },
            modifier.background(MaterialTheme.colorScheme.surfaceContainerLowest).focusRequester(focus)
                .onFocusChanged { if (!it.isFocused) held.clear() }
                .onPreInterceptKeyBeforeSoftKeyboard(::handle).onPreviewKeyEvent(::handle),
            colors = OutlinedTextFieldDefaults.colors(focusedBorderColor=androidx.compose.ui.graphics.Color.Transparent,
                unfocusedBorderColor=androidx.compose.ui.graphics.Color.Transparent),
            maxLines = if (expanded) Int.MAX_VALUE else if (short) 1 else 4, placeholder = {
                Text(t(if (running) "vibe.message_running" else "vibe.message"), fontSize = 14.sp, maxLines = if (short) 1 else 2, overflow = TextOverflow.Ellipsis)
            })
    }
    // Only one field owns the IME. Both layouts edit the chat's original TextFieldValue.
    var returnFocus by remember(chatKey) { mutableStateOf(false) }
    if (expanded) {
        Dialog(onDismissRequest = { if (!act(Key.Escape)) collapseDraft() },
            properties = DialogProperties(usePlatformDefaultWidth = false)) {
            ExpandedDraftEditor(focus, { suggestions() }, { editor(it) })
            LaunchedEffect(chatKey) {
                focus.requestFocus()
                returnFocus = true
            }
        }
        return
    }
    if (returnFocus) LaunchedEffect(chatKey) {
        returnFocus = false
        if (popup == null && prompt == null) focus.requestFocus()
    }
    VibeBack(search != null) { act(Key.Escape) }
    if (!inline) suggestions()
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
        editor(Modifier.weight(1f))
        VIcon(UiIcons.expand, t("vibe.expand_draft")) { expandDraft(chatKey) }
        if (inline) {
            // On very small splits the expanded editor has room for the path list.
            if (search != null && inlinePaths) Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically) {
                paths.getOrNull(search.index)?.let { path ->
                    VAction(path, true) {
                        if (act(Key.Enter)) focus.requestFocus()
                    }
                    VIcon(UiIcons.arrowDown, t("vibe.forward")) { act(Key.DirectionDown) }
                }
                VAction(t("vibe.cancel")) { if (act(Key.Escape)) focus.requestFocus() }
            }
            // Beside Stop and Send it would leave no room to type.
            if (!narrow || !running) EnterSendCheckbox(enterSends, onEnterSendsChange, compact = true)
            primary()
        }
    }
    if (!inline) {
        if (narrow) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(VibeGap), content = tools)
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
            if (!narrow) tools()
            if (!narrow) permission()
            EnterSendCheckbox(enterSends, onEnterSendsChange, compact = false)
            // Send keeps its full width. The switch takes what the second row has left.
            if (narrow) Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) { permission() }
            primary()
        }
    }
}

@Composable private fun VibeMemory.ExpandedDraftEditor(
    focus: FocusRequester, suggestions: @Composable () -> Unit, editor: @Composable (Modifier) -> Unit,
) {
    val chatKey = key
    val draft = drafts[chatKey]
    Surface(Modifier.imePadding().padding(8.dp).widthIn(max = 960.dp).fillMaxSize()) {
        BoxWithConstraints {
            val compact = maxHeight < 240.dp
            Column(Modifier.fillMaxSize()) {
                Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)
                    .padding(start = VibeInset), verticalAlignment = Alignment.CenterVertically) {
                    Text(chat?.name.orEmpty().ifBlank { t("vibe.new") }, Modifier.weight(1f),
                        fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    VAction("@", modifier = Modifier.semantics { contentDescription = t("vibe.reference") }) {
                        if (key == chatKey && startReference()) focus.requestFocus()
                    }
                    VAction(t("vibe.send"), modifier = Modifier.widthIn(min = 64.dp, max = 96.dp),
                        style = VActionStyle.Primary, enabled = canSend && draft?.text?.isNotBlank() == true) {
                        if (key == chatKey) send()
                    }
                    VIcon(UiIcons.close, t("common.close")) { collapseDraft() }
                }
                if (!compact) AsideHint()
                if (warning.isNotBlank()) Text(warning, Modifier.padding(horizontal = VibeInset), maxLines = 2,
                    overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.error)
                suggestions()
                editor(Modifier.weight(1f).fillMaxWidth())
            }
        }
    }
}
