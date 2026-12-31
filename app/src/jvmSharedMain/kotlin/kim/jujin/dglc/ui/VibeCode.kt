package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.*
import kim.jujin.dglc.AppModel
import kim.jujin.dglc.FileTabKey
import kim.jujin.dglc.core.t
import kim.jujin.dglc.ui.VibeScreen.*

@Composable internal fun VibeMemory.FilesView() {
    val model = LocalAppModel.current
    val folder = trees[scope]
    VStrip {
        if (folder != null && folder.folder != ".") {
            VIcon(UiIcons.arrowUp, t("vibe.previous")) { openFile(folder.parent) }
            VLabel(folder.folder)
        }
        VAction(t("vibe.refresh")) { openFile(folder?.folder ?: ".") }
        VAction("SFTP") {
            val source = source(host)
            if (model != null && source != null && model.showProjectFiles(source)) {
                model.modify { it.copy(preferences = it.preferences.copy(vibeMode = false)) }
            } else warning = t("vibe.offline")
        }
    }
    LazyColumn(Modifier.fillMaxSize(), state = lists.getOrPut("tree:$scope:${folder?.folder}") { LazyListState() }) {
        items(folder?.entries.orEmpty().filter { it.name.contains(query,true) }) { item ->
            val path = item.name
            val selected = path == active[scope]
            Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                .background(if (selected) MaterialTheme.colorScheme.secondaryContainer else MaterialTheme.colorScheme.surface)
                .semantics { this.selected = selected }.clickable { openFile(path) }
                .padding(horizontal = VibeInset), verticalAlignment = Alignment.CenterVertically) {
                if (item.directory) UiGlyph(UiIcons.folder) else Spacer(Modifier.width(20.dp))
                Text(path.substringAfterLast('/'), Modifier.padding(start = VibeGap), fontSize = 14.sp)
            }
        }
    }
}
private data class EditorTool(
    val label: String, val icon: ImageVector, val active: Boolean = false, val click: () -> Unit,
)

@Composable private fun RowScope.EditorTools(buffer: VibeBuffer, reload: () -> Unit, close: () -> Unit) {
    val editor = buffer.editor
    val tools = buildList {
        if (buffer.editing) {
            add(EditorTool(t("editor.undo"), UiIcons.undo) { editor.history(false) })
            add(EditorTool(t("editor.redo"), UiIcons.redo) { editor.history(true) })
        }
        add(EditorTool(t("editor.find"), UiIcons.search, editor.searching) { editor.searching = !editor.searching })
        add(EditorTool(t("editor.wrap"), UiIcons.wrap, editor.wrap) { editor.wrap = !editor.wrap })
        add(EditorTool(t("vibe.refresh"), UiIcons.refresh, click = reload))
        add(EditorTool(t("common.close"), UiIcons.close, click = close))
    }
    // Measure the remaining space after the localized Save/Cancel buttons.
    BoxWithConstraints(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
        val slots = (maxWidth / VibeTarget).toInt()
        val visible = if (slots >= tools.size) tools.size else (slots - 1).coerceAtLeast(0)
        Row {
            for (tool in tools.take(visible)) VIcon(tool.icon, tool.label, tool.active, click = tool.click)
            if (visible < tools.size) Box {
                var menu by remember(buffer, visible) { mutableStateOf(false) }
                VIcon(UiIcons.more, t("common.more"), menu) { menu = true }
                DropdownMenu(menu, onDismissRequest = { menu = false }) {
                    for (tool in tools.drop(visible)) DropdownMenuItem(
                        text = { Text(tool.label) }, leadingIcon = { UiGlyph(tool.icon) },
                        trailingIcon = { if (tool.active) UiGlyph(UiIcons.check) },
                        modifier = Modifier.semantics { if (tool.active) selected = true },
                        onClick = { menu = false; tool.click() })
                }
            }
        }
    }
}

@Composable internal fun VibeMemory.Editor() {
    val buffer = current ?: return
    val doc = buffer.base
    val editor = buffer.editor
    val copy = rememberPublicKeyCopier()
    val k = scope to doc.file
    fun discard(close: Boolean) {
        if (editor.saving) return
        fun clear() {
            if (close) {
                closeFile(k)
            } else documents[k] = VibeBuffer(buffer.latest ?: doc)
        }
        if (editor.dirty) ask(t("editor.discard"),context = t("editor.discard_note")) { clear() } else clear()
    }
    val prefix = editor.value.text.take(editor.value.selection.min)
    val line = prefix.count { it=='\n' }+1
    if (tabs.wide || documents.keys.count { it.first == scope } > 1) VStrip {
        documents.filterKeys { it.first==scope }.forEach { (id,b) ->
            VTab((if(b.editor.dirty) "● " else "")+id.second.substringAfterLast('/'),id==k) { active[scope]=id.second }
        }
    }
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)
        .padding(horizontal = VibeInset), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
        if (buffer.editing) {
            VAction(t("common.save"), style = VActionStyle.Primary,
                enabled = editor.dirty && !editor.saving && buffer.latest == null) { save(buffer) }
            VAction(t("common.cancel")) { discard(false) }
        } else if (doc.editable) VAction(t("common.edit"),true) { buffer.editing = true }
        EditorTools(buffer, reload = { openFile(doc.file) }, close = { discard(true) })
    }
    HorizontalDivider()
    if (editor.searching) VStrip {
        OutlinedTextField(editor.query, {editor.query=it},Modifier.width(128.dp),singleLine=true)
        VAction(t("editor.next")) { editor.find() }
        VAction(t("vibe.line")) {
            val n=editor.query.toIntOrNull()?.takeIf { it>0 } ?: return@VAction
            val text=editor.value.text
            val start=text.lineSequence().take(n-1).sumOf { it.length+1 }.coerceAtMost(text.length)
            editor.change(editor.value.copy(selection=TextRange(start,text.indexOf('\n',start).let { if(it<0) text.length else it })))
        }
        if (buffer.editing) {
            OutlinedTextField(editor.replacement, {editor.replacement=it},Modifier.width(128.dp),singleLine=true)
            VAction(t("editor.replace")) { editor.replace(false) }
            VAction(t("editor.replace_all")) { editor.replace(true) }
        }
    }
    VLabel((if (editor.dirty) "● " else "")+t(if(buffer.editing) "vibe.edit" else "vibe.read")+
        "    Ln $line  Col ${prefix.substringAfterLast('\n').length+1}    UTF-8 ${doc.newline}",Modifier.fillMaxWidth()
        .background(MaterialTheme.colorScheme.surfaceContainer).padding(VibeInset, 4.dp), true)
    editor.error?.let { Text(it,fontSize=12.sp,color=MaterialTheme.colorScheme.error) }
    val latest=buffer.latest
    if (latest!=null) {
        Text(t("vibe.changed"), Modifier.padding(VibeInset, 4.dp), fontSize = 13.sp, color = MaterialTheme.colorScheme.error)
        VStrip {
            VAction(t("vibe.compare")) { buffer.compare=!buffer.compare }
            VAction(t("vibe.copy")) { copy(editor.value.text) }
            VAction(t("vibe.reload")) { discard(false) }
        }
    }
    Column(Modifier.fillMaxSize()) {
        if (latest!=null && buffer.compare) LazyColumn(Modifier.weight(1f)) {
            for ((label,body) in listOf("vibe.original" to doc.text, "vibe.mine" to editor.value.text, "vibe.latest" to latest.text)) {
                item { VHeading(t(label)); SelectionContainer { Text(body,fontSize=13.sp,fontFamily=FontFamily.Monospace) } }
            }
        } else key(editor) { VibeCodeField(buffer,Modifier.weight(1f).fillMaxWidth(),!buffer.editing || editor.saving) }
        val chatKey = key
        VStrip {
            VAction(t("vibe.reference_lines"), enabled = canEditDraft) { attachLines(chatKey, buffer, code = false) }
            if (!editor.value.selection.collapsed) {
                VAction(t("vibe.attach"), enabled = canEditDraft) { attachLines(chatKey, buffer, code = true) }
            }
        }
    }
}
@Composable internal fun VibeMemory.ChangeList() {
    val git = changes[key]
    VStrip {
        VTab(t("vibe.original"),git?.workspace.isNullOrEmpty()) { submit(command("git")) }
        for (w in overview.workspaces) VTab("±  ${w.task.take(6)} · ${w.base.take(7)}",w.id==git?.workspace) {
            submit(command("git","workspace" to w.id))
        }
    }
    LazyColumn(Modifier.fillMaxSize(), state = lists.getOrPut("changes:$key") { LazyListState() }) {
        if (git==null) item { VLabel(t("vibe.empty")) }
        else {
            item { VHeading(git.base.take(12).ifEmpty { t("vibe.changes") }) }
            items(git.changes.filter { it.name.contains(query,true) }) { file ->
                Row(Modifier.fillMaxWidth().heightIn(min=48.dp).clickable {
                    if (submit(command("diff","name" to file.name,"workspace" to git.workspace,"target" to git.target))!=null) go(Diff)
                }.padding(10.dp)) {
                    Text("${file.status}  ${file.name}",Modifier.weight(1f),fontSize=13.sp,fontFamily=FontFamily.Monospace)
                    VLabel("+${file.added} −${file.removed}",accent=true)
                }
            }
            items(git.modules) { m ->
                val path=m.str("path")
                val flags=listOf("vibe.dirty","vibe.conflict","vibe.mismatch").filter { m.str(it.substringAfter("."))=="true" }.map { t(it) }
                Text("$path  ${flags.joinToString()}\n${m.str("current")} → ${m.str("commit")}",fontSize=13.sp)
                VStrip {
                    if (m.str("initialized")=="true") {
                        VAction(t("vibe.changes")) { submit(command("git","target" to path)) }
                        VAction(t("vibe.target"), enabled = canEditDraft) {
                            confirm("vibe.target", command("send", "target" to path), hint = t("vibe.message"))
                        }
                    }
                    if (m.str("dirty")!="true" && m.str("conflict")!="true" && (m.str("initialized")!="true" || m.str("mismatch")=="true"))
                        VAction(t("vibe.checkout")) { confirm("vibe.checkout",command("module","target" to path,
                            "current" to m.str("current"),"commit" to m.str("commit")),"$path → ${m.str("commit")}") }
                }
            }
        }
    }
}

@Composable internal fun VibeMemory.DiffView() {
    val d=diffs[key] ?: return ChangeList()
    val w=overview.workspaces.find { it.id==d.workspace }
    val notes=comments[key].orEmpty()
    val scopeKey=key
    var from by remember(d.file,d.digest) { mutableStateOf<VibeDiffLine?>(null) }
    fun annotate(to: VibeDiffLine) {
        val begin=from ?: to
        val side=if(begin.new!=null) "new" else "old"
        val start=begin.new ?: begin.old ?: return
        val end=(if(side=="new") to.new else to.old) ?: return
        val range=minOf(start,end)..maxOf(start,end)
        val context=d.lines.filter { (if(side=="new") it.new else it.old) in range }.joinToString("\n") { it.text }.take(4096)
        ask(t("vibe.comment"),t("vibe.comment"),"${d.file}   ${range.first}–${range.last}\n$context") { body ->
            comments[scopeKey] = notes + VibeReviewComment(d.workspace,w?.task.orEmpty(),d.file,d.digest,side,range.first,range.last,context,body)
            from=null
        }
    }
    VStrip {
        VAction(t(if(split)"vibe.unified" else "vibe.split")) { split=!split }
        VAction(t("vibe.recheck")) { submit(command("diff","name" to d.file,"workspace" to d.workspace,"target" to d.target)) }
        if (w?.status=="review") VAction(t("vibe.apply_all"),true) {
            confirm("vibe.apply_all",command("apply","workspace" to w.id,"digest" to w.digest),w.path)
        }
    }
    VHeading(d.file)
    Column(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.weight(1f), state = lists.getOrPut("diff:$key:${d.file}:${d.digest}") { LazyListState() }) {
            items(d.lines) { line ->
                val scheme=MaterialTheme.colorScheme
                val color=when(line.kind) { "+"->scheme.secondaryContainer;"-"->scheme.errorContainer;else->scheme.surface }
                Row(Modifier.fillMaxWidth().heightIn(min=48.dp).background(color).combinedClickable(
                    onClick={if(line.kind!="meta") { if(from==null) from=line else annotate(line) }}, onLongClick={annotate(line)},
                    onLongClickLabel=t("vibe.comment")).padding(4.dp)) {
                    val old=line.old?.toString().orEmpty()
                    val new=line.new?.toString().orEmpty()
                    if (split && line.kind!="meta") for(n in listOf(old,new))
                        Text(if(n.isEmpty()) "" else "$n ${line.text}",Modifier.weight(1f),fontFamily=FontFamily.Monospace,fontSize=12.sp)
                    else Text("${old.padStart(3)} ${new.padStart(3)} ${line.text}",fontFamily=FontFamily.Monospace,fontSize=12.sp)
                }
            }
        }
        from?.let { start -> VAction("${t("vibe.comment")}  ${start.new ?: start.old} · ${t("vibe.range")}") { annotate(start) } }
        if (notes.isNotEmpty()) VAction("${t("vibe.feedback")}  ${notes.size}", true, enabled = canEditDraft) {
            if (attach(notes.joinToString("\n") { c ->
                val outdated=if(c.file==d.file && c.workspace==d.workspace && c.digest!=d.digest) t("vibe.outdated") else ""
                "$outdated ${c.file}:${c.start}-${c.end} (${c.side} ${c.task} ${c.digest})\n${c.context}\n${c.body}\n"
            })) comments.remove(scopeKey)
        }
    }
}

/** Reads over a connection of its own, so the chat and an open SFTP tab stay as they are. */
@Composable internal fun VibeMemory.VibePreviewDialog(model: AppModel) {
    val request = preview ?: return
    val files = model.fileTabs
    val target = clients[request.host]?.host
    val file = files?.previewReference(request.path)
    if (request.scope != scope || files == null || target == null || file == null) {
        SideEffect { preview = null }
        return
    }
    VibeFilePreview(file, target.alias, { preview = null }) {
        files.preview(FileTabKey(target.id, null), file, target, "")
    }
}
