package kim.jujin.dglc.ui

import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import kim.jujin.dglc.ClientConnection
import kim.jujin.dglc.ComposerHistory
import kim.jujin.dglc.TextComposer
import kim.jujin.dglc.core.displayTreeText
import kim.jujin.dglc.core.graphemeCount
import kim.jujin.dglc.core.sessionName
import kim.jujin.dglc.core.t
import kim.jujin.dglc.core.tr
import kotlinx.coroutines.delay
import java.time.ZoneId
import java.time.format.DateTimeFormatter

internal expect fun mobileInputDialogProperties(): DialogProperties

@Composable internal fun PaneToolbarToggle(visible: Boolean, toggle: () -> Unit) {
    IconToggleButton(checked = visible, onCheckedChange = { toggle() }, modifier = Modifier.semantics {
        contentDescription = if (visible) t("input.collapse_pane_tools") else t("input.expand_pane_tools")
        stateDescription = if (visible) t("input.expanded") else t("input.collapsed")
    }) {
        val color = if (visible) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
        UiGlyph(UiIcons.splitHorizontal, tint = color)
    }
}

@Composable internal fun KeyboardIcon() {
    UiGlyph(UiIcons.keyboard, Modifier.size(18.dp))
}

/** "host · session" for the composer: the session captured on open, else the live one. */
@Composable internal fun composerSession(client: ClientConnection, composer: TextComposer): String {
    val remote by client.remote.collectAsState()
    val session by client.session.collectAsState()
    val target = (composer.targetSession ?: session)?.let(remote::sessionName) ?: t("common.select_session")
    return "${displayTreeText(client.host.alias)} · $target"
}

@Composable internal fun TextInputDialog(composer: TextComposer, focus: TerminalFocus, current: () -> Boolean, ready: Boolean, session: String) {
    val value by composer.value.collectAsState()
    val sending by composer.sending.collectAsState()
    val error by composer.error.collectAsState()
    val saved by composer.history.entries.collectAsState()
    var showHistory by remember(composer) { mutableStateOf(false) }
    val requester = remember { FocusRequester() }
    Dialog(onDismissRequest = composer::dismiss,
        properties = mobileInputDialogProperties()) {
        BoxWithConstraints(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 12.dp, vertical = 4.dp),
            contentAlignment = Alignment.Center) {
            // The extra row of actions on phones must still leave space for the editor above the IME.
            val compact = maxHeight < (if (maxWidth < 500.dp) 390.dp else 340.dp)
            // In landscape some keyboards leave less than 80dp. Use just the editor and action rows.
            val shortWide = maxHeight < 150.dp && maxWidth >= 520.dp * LocalDensity.current.fontScale
            val keyboard = LocalSoftwareKeyboardController.current
            val windowFocused = LocalWindowInfo.current.isWindowFocused
            LaunchedEffect(windowFocused, maxWidth, showHistory) {
                if (windowFocused && !showHistory) { withFrameNanos { }; requester.requestFocus(); keyboard?.show() }
            }
            Surface(Modifier.widthIn(max = if (shortWide) 720.dp else 560.dp).fillMaxWidth(), color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                Column(Modifier.heightIn(max = minOf(maxHeight, 420.dp)).padding(if (compact) 4.dp else 16.dp),
                    verticalArrangement = Arrangement.spacedBy(if (compact) 2.dp else 8.dp)) {
                    if (!compact) Text(t("input.compose_text"), style = MaterialTheme.typography.titleLarge)
                    val sessionLabel: @Composable (Modifier) -> Unit = { modifier ->
                        Text(tr("input.target_session", session), modifier, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            fontSize = if (compact) 11.sp else 13.sp, lineHeight = if (compact) 14.sp else 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    val count: @Composable () -> Unit = {
                        Text(tr("input.character_count", graphemeCount(value.text)), color = MaterialTheme.colorScheme.onSurfaceVariant,
                            fontSize = if (compact) 11.sp else 12.sp, lineHeight = if (compact) 14.sp else 18.sp, maxLines = 1)
                    }
                    if (!compact) sessionLabel(Modifier.fillMaxWidth())
                    val errorLabel: @Composable (String) -> Unit = {
                        Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall,
                            maxLines = if (compact) 1 else 3, overflow = TextOverflow.Ellipsis)
                    }
                    // Keep one editor/input session when rotation or IME insets change the layout.
                    Row(Modifier.weight(1f, fill = false).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        val field = Modifier.weight(1f).focusRequester(requester).semantics { contentDescription = t("input.text_send") }
                        BasicTextField(value, composer::edit, readOnly = sending,
                            modifier = field.border(1.dp, MaterialTheme.colorScheme.primary).padding(if (compact) 4.dp else 12.dp),
                            textStyle = (if (compact) MaterialTheme.typography.bodyMedium else MaterialTheme.typography.bodyLarge)
                                .copy(color = MaterialTheme.colorScheme.onSurface),
                            cursorBrush = SolidColor(MaterialTheme.colorScheme.primary), minLines = if (compact) 1 else 3, maxLines = 8)
                        if (shortWide) Column(Modifier.weight(0.5f), horizontalAlignment = Alignment.End) {
                            sessionLabel(Modifier)
                            val message = error
                            if (message == null) count() else errorLabel(message)
                        }
                    }
                    if (!shortWide) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (compact) {
                                sessionLabel(Modifier.weight(1f))
                            } else Spacer(Modifier.weight(1f))
                            count()
                        }
                        if (!compact) Text(t("input.enter_hint"), fontSize = 12.sp)
                        error?.let { errorLabel(it) }
                    }
                    ComposerActions(compact, saved.size, sending, value.text.isNotBlank(), ready && value.text.isNotEmpty(),
                        save = { composer.saveAndClear(); requester.requestFocus(); keyboard?.show() },
                        show = { showHistory = true }, hide = composer::dismiss,
                        send = { enter -> composer.send(current, focus.preparePaste, enter) })
                }
            }
        }
    }
    if (showHistory) SavedTextsDialog(composer, saved) { showHistory = false }
}

@Composable private fun ComposerActions(compact: Boolean, count: Int, sending: Boolean, canSave: Boolean, canSend: Boolean,
    save: () -> Unit, show: () -> Unit, hide: () -> Unit, send: (Boolean) -> Unit) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val narrow = maxWidth < 510.dp * LocalDensity.current.fontScale
        val small = compact || narrow
        val button = if (compact) Modifier.height(32.dp) else Modifier
        val padding = if (small) PaddingValues(horizontal = 6.dp, vertical = 2.dp) else ButtonDefaults.TextButtonContentPadding
        val gap = if (small) 4.dp else 8.dp
        val actions: @Composable () -> Unit = {
            Row(horizontalArrangement = Arrangement.spacedBy(gap)) {
                BorderedButton(save, button, !sending && canSave, contentPadding = padding) {
                    Text(t("input.save_clear"), fontSize = if (small) 12.sp else 14.sp)
                }
                BorderedButton(show, button, enabled = !sending, contentPadding = padding) {
                    Text(tr("input.saved_texts", count), fontSize = if (small) 12.sp else 14.sp)
                }
            }
        }
        val finish: @Composable () -> Unit = {
            Row(horizontalArrangement = Arrangement.spacedBy(gap)) {
                BorderedButton(hide, button, contentPadding = padding) { Text(t("input.hide")) }
                BorderedButton({ send(false) }, button, !sending && canSend, contentPadding = padding) {
                    Text(if (sending) t("input.sending") else t("input.send"))
                }
                BorderedButton({ send(true) }, button.semantics { contentDescription = t("input.send_with_enter") },
                    enabled = !sending && canSend, contentPadding = padding) {
                    Text(t("input.send"), Modifier.clearAndSetSemantics {})
                    Spacer(Modifier.width(4.dp))
                    UiGlyph(UiIcons.enter, Modifier.size(18.dp))
                }
            }
        }
        CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides if (compact) 0.dp else 48.dp) {
            if (narrow) Column(Modifier.fillMaxWidth()) {
                actions()
                Box(Modifier.align(Alignment.End)) { finish() }
            } else Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                actions()
                finish()
            }
        }
    }
}

private val savedTime = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss")

@Composable private fun SavedTextsDialog(composer: TextComposer, saved: List<ComposerHistory.Entry>, back: () -> Unit) {
    var confirm by remember { mutableStateOf(false) }
    Dialog(onDismissRequest = back, properties = mobileInputDialogProperties()) {
        Box(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(12.dp), contentAlignment = Alignment.Center) {
            Surface(Modifier.widthIn(max = 560.dp).fillMaxWidth(), color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                Column(Modifier.heightIn(max = 520.dp).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(tr("input.saved_texts", saved.size), style = MaterialTheme.typography.titleLarge)
                    if (saved.isEmpty()) Text(t("input.saved_empty"))
                    else LazyColumn(Modifier.weight(1f, fill = false)) {
                        item { Text(t("input.saved_hint"), style = MaterialTheme.typography.bodySmall) }
                        items(saved) { entry ->
                            key(entry) {
                                SavedTextRow(entry, select = { composer.insert(entry); back() },
                                    remove = { composer.history.remove(entry) })
                            }
                            HorizontalDivider()
                        }
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        BorderedButton({ confirm = true }, enabled = saved.isNotEmpty()) { Text(t("input.saved_clear")) }
                        BorderedButton(back) { Text(t("common.back")) }
                    }
                }
            }
        }
    }
    if (confirm) AlertDialog(onDismissRequest = { confirm = false }, title = { Text(t("input.saved_confirm")) },
        confirmButton = { BorderedButton({ composer.history.clear(); confirm = false }) { Text(t("input.saved_clear")) } },
        dismissButton = { BorderedButton({ confirm = false }) { Text(t("common.cancel")) } })
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun SavedTextRow(entry: ComposerHistory.Entry, select: () -> Unit, remove: () -> Unit) {
    val interaction = remember { MutableInteractionSource() }
    val hovered by interaction.collectIsHoveredAsState()
    var preview by remember { mutableStateOf(false) }
    LaunchedEffect(hovered) {
        if (hovered) {
            delay(500)
            preview = true
        }
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(Modifier.weight(1f)) {
            // One gesture detector owns both actions so releasing a long press never inserts.
            Column(Modifier.fillMaxWidth().combinedClickable(interaction, LocalIndication.current,
                onLongClick = { preview = true }, onClick = select).padding(vertical = 8.dp)) {
                Text(entry.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(savedTime.format(entry.savedAt.atZone(ZoneId.systemDefault())), style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (preview) Popup(
                popupPositionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
                onDismissRequest = { preview = false }, properties = PopupProperties(focusable = true)
            ) {
                Surface(Modifier.widthIn(max = 360.dp).heightIn(max = 240.dp), shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.inverseSurface, contentColor = MaterialTheme.colorScheme.inverseOnSurface) {
                    Column(Modifier.padding(12.dp)) {
                        Text(entry.text, Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()))
                        TextButton({ preview = false }, Modifier.align(Alignment.End)) {
                            Text(t("common.close"), color = MaterialTheme.colorScheme.inversePrimary)
                        }
                    }
                }
            }
        }
        BorderedButton(remove) { Text(t("input.saved_remove")) }
    }
}
