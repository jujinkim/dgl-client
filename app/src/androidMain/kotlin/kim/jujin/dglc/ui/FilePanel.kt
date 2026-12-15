package kim.jujin.dglc.ui

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*

@Composable internal actual fun PlatformFilePanel(files: FileTabs, key: FileTabKey, state: FileTabState,
    terminal: () -> Unit, close: () -> Unit, back: Boolean) {
    val path = state.listing.path
    var preview by remember(key, path) { mutableStateOf<PreviewReference?>(null) }
    preview?.let { file ->
        FilePreviewDialog(file, state.title, close = { preview = null }) { files.preview(key, file) }
    }
    var uploadTo by rememberSaveable { mutableStateOf("") }
    var downloadFrom by rememberSaveable { mutableStateOf(arrayListOf<String>()) }
    var confirmDelete by rememberSaveable { mutableStateOf(false) }
    var naming by rememberSaveable { mutableStateOf(Naming.None) }
    val chosen = state.listing.entries.filter { it.name in state.selected }
    val uploadFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) files.copy(key, FileCopy(true, uris.map(Uri::toString), uploadTo))
    }
    val download = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        uri?.let { files.copy(key, FileCopy(false, downloadFrom, it.toString())) }
    }
    state.editor?.let { editor ->
        SftpEditor(editor, { files.saveText(key) }, { files.closeEditor(key) })
    }
    BackHandler(enabled = back && state.editor == null, onBack = terminal)
    Column(Modifier.fillMaxSize().padding(vertical = 8.dp)) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            BorderedButton(terminal) { Text(t("files.terminal")) }
            Text(state.title, Modifier.weight(1f).padding(start = 8.dp), style = MaterialTheme.typography.labelMedium,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            TextButton(close) { Text(t("files.close_sftp")) }
        }
        if (path.isNotEmpty()) Breadcrumbs(path) { files.browse(key, it) }
        Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically) {
                TextButton({ files.browse(key, path.substringBeforeLast('/').ifEmpty { "/" }) }, enabled = path.isNotEmpty() && path != "/") { Text(t("files.up")) }
                val target = chosen.singleOrNull()?.takeIf { it.regular && !it.directory }
                val reference = remember(path, target) {
                    target?.let {
                        val raw = path.trimEnd('/') + "/" + it.name
                        files.previewReference(raw)?.takeIf { ref -> ref.path == raw }
                    }
                }
                if (reference != null) TextButton({ preview = reference }, enabled = state.editable && !state.loading) {
                    Text(t("preview.open"))
                }
                TextButton({ target?.let { files.editText(key, it.name) } }, enabled = target != null && state.editable && !state.loading) {
                    Text(t("common.edit"))
                }
                TextButton({ uploadTo = path; uploadFiles.launch(arrayOf("*/*")) }, enabled = path.isNotEmpty()) { Text(t("files.upload")) }
                // Folders can only be deleted for now, so a selection with any folder disables download.
                TextButton({ downloadFrom = ArrayList(chosen.map { path.trimEnd('/') + "/" + it.name }); download.launch(null) },
                    enabled = chosen.isNotEmpty() && chosen.all(FileEntry::regular)) { Text(t("files.download")) }
                TextButton({ naming = Naming.Folder }, enabled = state.editable) { Text(t("files.new_folder")) }
                TextButton({ naming = Naming.Rename }, enabled = state.editable && state.renameTarget != null) {
                    Text(t("common.rename_ellipsis"))
                }
                TextButton({ confirmDelete = true }, enabled = chosen.isNotEmpty() && !state.deleting && !state.working) { Text(t("common.delete")) }
            }
            TextButton({ files.browse(key, state.browsePath ?: path.takeIf(String::isNotEmpty)) }) { Text(t("common.refresh")) }
        }
        if (state.loading || state.deleting || state.working) LinearProgressIndicator(Modifier.fillMaxWidth())
        Column(Modifier.padding(horizontal = 8.dp)) {
            state.listing.fallback?.let { Text(tr("files.fallback", it)) }
            if (state.deleting) Text(t("files.deleting"))
            if (state.working) Text(t("files.working"))
            if (state.loading) Text(state.browsePath?.let { tr("files.loading_path", it) } ?: t("files.loading"))
            state.error?.let { error ->
                Text(state.browsePath?.let { tr("files.path_error", it, error) } ?: error, color = MaterialTheme.colorScheme.error)
            }
            if (path.isNotEmpty() && state.listing.entries.isEmpty()) Text(t("files.empty"))
            state.fingerprint?.let { fp ->
                Text(tr("workspace.first_connection_prompt", state.endpoint, fp))
                TextButton({ files.trust(key) }) { Text(t("workspace.trust_after_verify")) }
            }
        }
        CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides 36.dp) {
            val line = MaterialTheme.colorScheme.outlineVariant
            val muted = MaterialTheme.colorScheme.onSurfaceVariant
            val small = MaterialTheme.typography.bodySmall
            if (path.isNotEmpty() && state.listing.entries.isNotEmpty()) {
                // The header shares the row cells so the detail columns line up as a grid.
                GridLine(line, Modifier.background(MaterialTheme.colorScheme.surfaceVariant).heightIn(min = 28.dp)) {
                    Spacer(Modifier.width(44.dp))
                    Text(t("files.name"), Modifier.weight(1f), style = MaterialTheme.typography.labelMedium, maxLines = 1)
                    DetailCell(t("files.modified"), MODIFIED_WIDTH, line, muted, MaterialTheme.typography.labelMedium)
                    DetailCell(t("files.size"), SIZE_WIDTH, line, muted, MaterialTheme.typography.labelMedium, TextAlign.End)
                }
            }
            LazyColumn(Modifier.fillMaxWidth().weight(1f)) {
                items(state.listing.entries, key = { it.name }) { entry ->
                    // Every row has the same height and checkbox; tapping a folder opens it, tapping a file selects it.
                    GridLine(line, Modifier.heightIn(min = 36.dp)
                        .clickable(enabled = entry.selectable, role = if (entry.directory) Role.Button else Role.Checkbox) {
                            if (entry.directory) files.browse(key, path.trimEnd('/') + "/" + entry.name)
                            else files.toggle(key, entry.name)
                        }) {
                        Checkbox(entry.name in state.selected, { files.toggle(key, entry.name) }, enabled = entry.selectable,
                            modifier = Modifier.width(44.dp).semantics { contentDescription = entry.name })
                        Text(entry.label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                        DetailCell(entry.modifiedLabel(), MODIFIED_WIDTH, line, muted, small)
                        DetailCell(entry.sizeLabel, SIZE_WIDTH, line, muted, small, TextAlign.End)
                    }
                }
            }
        }
        if (confirmDelete && chosen.isNotEmpty()) {
            AlertDialog(onDismissRequest = { confirmDelete = false },
                title = { Text(tr("files.delete_confirm", chosen.size.toString())) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(chosen.take(DELETE_PREVIEW).joinToString("\n") { it.label } +
                            if (chosen.size > DELETE_PREVIEW) "\n…" else "", style = MaterialTheme.typography.bodyMedium)
                        if (chosen.any(FileEntry::directory)) Text(t("files.delete_folder_warning"), color = MaterialTheme.colorScheme.error)
                        Text(t("files.delete_note"))
                    }
                },
                confirmButton = {
                    TextButton({ confirmDelete = false; files.delete(key, chosen.map(FileEntry::name).toSet()) }) {
                        Text(t("common.delete"), color = MaterialTheme.colorScheme.error)
                    }
                },
                dismissButton = { TextButton({ confirmDelete = false }) { Text(t("common.cancel")) } })
        }
        when (naming) {
            Naming.None -> {}
            Naming.Folder -> NameDialog(t("files.new_folder_title"), "", { naming = Naming.None }) {
                naming = Naming.None; files.createFolder(key, it)
            }
            Naming.Rename -> state.renameTarget?.let { entry ->
                NameDialog(t("files.rename_title"), entry.name, { naming = Naming.None }) {
                    naming = Naming.None
                    if (it != entry.name) files.rename(key, entry.name, it)
                }
            } ?: LaunchedEffect(Unit) { naming = Naming.None }
        }
        if (state.transfers.isNotEmpty()) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                TextButton({ files.showTransfers(key, !state.transfersOpen) }, Modifier.weight(1f)) {
                    Text(tr("files.transfers", state.transfers.size.toString()), Modifier.weight(1f))
                    UiGlyph(if (state.transfersOpen) UiIcons.chevronDown else UiIcons.chevronRight)
                }
                TextButton({ files.clearFinished(key) }, enabled = state.transfers.values.any(FileProgress::succeeded)) {
                    Text(t("files.clear_finished"))
                }
            }
        }
        if (state.transfersOpen) LazyColumn(Modifier.heightIn(max = 160.dp).fillMaxWidth(), contentPadding = PaddingValues(horizontal = 8.dp)) {
            items(state.transfers.entries.toList().asReversed(), key = { it.key }) { (id, p) ->
                Column(Modifier.padding(vertical = 2.dp)) {
                    Text(p.error?.let { if (p.item.isEmpty()) it else "${p.item} · $it" }
                        ?: if (p.done) tr("files.completed", p.completed.toString())
                        else if (p.queued) tr("files.queued", state.transfers.queuePosition(id).toString())
                        else "${p.item} · ${percentLabel(p.percent(), p.bytes)}")
                    val muted = MaterialTheme.colorScheme.onSurfaceVariant
                    p.files.forEachIndexed { index, item ->
                        val percent = item.percent(p.finished(index))
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(item.name, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = muted,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                            LinearProgressIndicator(progress = { (percent ?: 0) / 100f }, Modifier.width(72.dp))
                            Text(percentLabel(percent, item.bytes), Modifier.width(48.dp), style = MaterialTheme.typography.bodySmall,
                                color = muted, textAlign = TextAlign.End, maxLines = 1)
                        }
                    }
                    state.targets[id]?.let { target ->
                        Text(tr(if (target.upload) "files.uploaded_to" else "files.saved_to", target.location),
                            style = MaterialTheme.typography.bodySmall, color = muted)
                    }
                    Row {
                        p.conflict?.let { path -> TextButton({ files.overwrite(key, id, path) }) { Text(tr("files.overwrite", path)) } }
                        if (!p.done) TextButton({ files.cancel(key, id) }) { Text(t("common.cancel")) }
                        if (p.error != null) TextButton({ files.retry(key, id) }) { Text(t("files.retry")) }
                    }
                }
            }
        }
    }
}

private enum class Naming { None, Folder, Rename }

/** Asks for one entry name; Enter or OK submits it. A rename starts with the current name selected. */
@Composable private fun NameDialog(title: String, initial: String, dismiss: () -> Unit, submit: (String) -> Unit) {
    var value by remember { mutableStateOf(TextFieldValue(initial, TextRange(0, initial.length))) }
    val focus = remember { FocusRequester() }
    val accept = { if (value.text.isNotEmpty()) submit(value.text) }
    LaunchedEffect(Unit) { focus.requestFocus() }
    AlertDialog(onDismissRequest = dismiss,
        title = { Text(title) },
        text = {
            OutlinedTextField(value, { value = it }, Modifier.fillMaxWidth().focusRequester(focus), singleLine = true,
                placeholder = { Text(t("common.name")) },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { accept() }))
        },
        confirmButton = { TextButton(accept, enabled = value.text.isNotEmpty()) { Text(t("common.ok")) } },
        dismissButton = { TextButton(dismiss) { Text(t("common.cancel")) } })
}

/** A row of the file grid with a bottom rule; detail cells draw their own left rule. */
@Composable private fun GridLine(line: Color, modifier: Modifier, content: @Composable RowScope.() -> Unit) {
    Row(modifier.fillMaxWidth().height(IntrinsicSize.Min).drawBehind {
        drawLine(line, Offset(0f, size.height), Offset(size.width, size.height), 1.dp.toPx())
    }.padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically, content = content)
}

@Composable private fun DetailCell(text: String, width: Dp, line: Color, color: Color, style: TextStyle,
    align: TextAlign = TextAlign.Start) {
    Box(Modifier.width(width).fillMaxHeight().drawBehind {
        drawLine(line, Offset.Zero, Offset(0f, size.height), 1.dp.toPx())
    }.padding(horizontal = 6.dp), contentAlignment = Alignment.CenterStart) {
        Text(text, Modifier.fillMaxWidth(), style = style, color = color, textAlign = align, maxLines = 1,
            overflow = TextOverflow.Ellipsis)
    }
}

/** Every ancestor of the open folder as a button, scrolled so the open folder stays visible. */
@Composable private fun Breadcrumbs(path: String, open: (String) -> Unit) {
    val scroll = rememberScrollState()
    LaunchedEffect(path, scroll.maxValue) { scroll.scrollTo(scroll.maxValue) }
    Row(Modifier.fillMaxWidth().horizontalScroll(scroll).padding(horizontal = 8.dp).semantics { contentDescription = path },
        verticalAlignment = Alignment.CenterVertically) {
        ancestors(path).forEachIndexed { index, target ->
            if (index > 0) UiGlyph(UiIcons.chevronRight)
            TextButton({ open(target) }, contentPadding = PaddingValues(horizontal = 6.dp)) {
                Text(if (target == "/") target else target.substringAfterLast('/'), maxLines = 1,
                    fontWeight = if (target == path) FontWeight.SemiBold else null)
            }
        }
    }
}

/** `/a/b` becomes `/`, `/a`, `/a/b`. */
internal fun ancestors(path: String): List<String> =
    listOf("/") + path.split('/').filter(String::isNotEmpty).runningReduce { a, b -> "$a/$b" }.map { "/$it" }

private const val DELETE_PREVIEW = 5
private val MODIFIED_WIDTH = 108.dp
private val SIZE_WIDTH = 60.dp

/** A percent label, or the streamed byte count while the size is unknown. */
private fun percentLabel(percent: Int?, bytes: Long) = percent?.let { "$it%" } ?: "$bytes B"
