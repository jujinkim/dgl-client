package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.serialization.json.*
import kotlinx.coroutines.launch

private val VibeMemory.running get() = overview.status in listOf("running","waiting","stopping")
private fun VibeMemory.pick(value: String) { picker = value; go(Models) }

private val fileLink = Regex("""\[([^]\n]+)]\(([^)\n]+)\)""")
@Composable private fun Markdown(body: String, links: List<String> = emptyList()) {
    val colors = MaterialTheme.colorScheme
    SelectionContainer {
        Text(remember(body, colors, links) {
            buildAnnotatedString {
                var code = false
                for (source in body.lines()) {
                    val line = if (code || links.isEmpty()) source else fileLink.replace(source) { link ->
                        if (link.groupValues[2].removePrefix("./") in links) link.groupValues[1] else link.value
                    }
                    if (line.startsWith("```")) { code = !code; continue }
                    if (length > 0) append("\n")
                    when {
                        code || line.startsWith('|') -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace,
                            fontSize = 13.sp, background = colors.surfaceContainer)) { append(line) }
                        line.startsWith('#') -> withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(line.trimStart('#',' ')) }
                        else -> (if (line.startsWith("- ")) "• "+line.drop(2) else line).split("**").forEachIndexed { i, part ->
                            withStyle(SpanStyle(fontWeight = if (i % 2 == 1) FontWeight.Bold else FontWeight.Normal)) {
                                part.split('`').forEachIndexed { j, piece ->
                                    if (j % 2 == 1) withStyle(SpanStyle(fontFamily=FontFamily.Monospace,color=colors.primary)) { append(piece) }
                                    else append(piece)
                                }
                            }
                        }
                    }
                }
            }
        }, fontSize = 15.sp, lineHeight = 22.sp)
    }
}

@Composable internal fun VibeMemory.ApprovalRequest(a: VibeApproval) {
    val label = when (a.kind) { "question" -> "vibe.question"; "plan" -> "vibe.plan"; "limit" -> "vibe.limit"; else -> "vibe.permission" }
    Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer).padding(horizontal=10.dp,vertical=5.dp)) {
        VLabel("◆  ${t(label)}",accent=true)
        SelectionContainer { Text(a.body, fontSize=13.sp, fontFamily=FontFamily.Monospace) }
        VStrip {
            fun choice(answer: Boolean) = command("decide", "approval" to a.id,"revision" to a.revision,"answer" to answer)
            VAction(t("vibe.decline")) { submit(choice(false)) }
            if (a.kind == "question") VAction(t("vibe.answer"),true) { confirm("vibe.answer",choice(true),hint=t("vibe.answer")) }
            else VAction(t("vibe.approve"),true) { submit(choice(true)) }
            if (a.kind in listOf("plan","limit")) VAction(t("vibe.revise")) {
                confirm("vibe.revise",command("revise","approval" to a.id,"revision" to a.revision),hint=t("vibe.message"))
            }
        }
    }
}

@Composable internal fun VibeMemory.Conversation() {
    val s = overview
    val list = lists.getOrPut(key) { LazyListState() }
    val pending = s.approvals.size
    LaunchedEffect(pending, screen) { if (pending == 0 && screen == Approval) back() }
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainerLow)) {
        VAction("${t("vibe.tasks")} ${s.tasks.count { it.status=="done" }}/${s.tasks.size}",modifier=Modifier.weight(1f)) { go(Tasks) }
        VAction("${t("vibe.approval")} $pending",pending>0,Modifier.weight(1f)) { if (pending>0) go(Approval) else go(Tasks) }
        VAction("${t("vibe.diff")} ${maxOf(s.git.str("count").toIntOrNull() ?: 0, s.workspaces.count { it.status=="review" })}",modifier=Modifier.weight(1f)) { showScreen(Changes) }
    }
    Column(Modifier.fillMaxSize()) {
        val messages = s.messages.filter { it.body.contains(query,true) }
        val tail = messages.size + pending + (if(s.older) 1 else 0) - 1
        var following by remember(key) { mutableStateOf(!list.canScrollForward) }
        LaunchedEffect(list) {
            snapshotFlow { list.isScrollInProgress to list.canScrollForward }.collect { (scrolling,more) ->
                if (scrolling || !more) following = !more
            }
        }
        LaunchedEffect(key,tail,messages.lastOrNull()?.body) {
            if (following && tail >= 0) list.scrollToItem(tail)
        }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(),state=list,contentPadding=PaddingValues(vertical=4.dp)) {
            if (s.older) item { VAction(t("vibe.more")) { following=false;submit(command("older")) } }
            if (s.messages.isEmpty()) item {
                Text(t(if (composerProfile.isEmpty()) "vibe.start" else "vibe.first_message"),Modifier.padding(10.dp))
                VAction(t("vibe.setup")) { go(Settings) }
            }
            items(messages, key={ it.seq }) { msg ->
                if (msg.role=="tool") {
                    var expanded by remember { mutableStateOf(false) }
                    Text("›  ${msg.body}",Modifier.fillMaxWidth().heightIn(min=48.dp).clickable { expanded = !expanded }.padding(10.dp),
                        fontSize=12.sp,fontFamily=FontFamily.Monospace,maxLines=if(expanded) Int.MAX_VALUE else 1,overflow=TextOverflow.Ellipsis)
                } else Column(Modifier.fillMaxWidth().padding(horizontal=12.dp,vertical=6.dp)) {
                    VLabel((if (msg.role=="user") t("vibe.you") else msg.agent.ifEmpty { t("vibe.main") }) +
                        "  " + timeOf(msg.time) + if (msg.streaming) " …" else "",accent=msg.role!="user")
                    Markdown(msg.body, msg.links)
                    msg.links.forEach { link -> VAction(link,true) { go(Files);openFile(link) } }
                }
            }
            items(s.approvals,key={it.id}) { ApprovalRequest(it) }
            if (!running && chat!=null) item {
                VStrip {
                    if (s.status in listOf("failed","stopped")) VAction(t("vibe.restart")) { confirm("vibe.restart",command("restart")) }
                    VAction(t("vibe.rename")) { confirm("vibe.rename",command("rename"),hint=t("vibe.name")) }
                    VAction(t(if(chat?.archived==1) "vibe.resume" else "vibe.archive")) { submit(command("archive")) }
                    VAction(t("vibe.delete")) { confirm("vibe.delete",command("delete"),chat?.name.orEmpty()) }
                }
            }
        }
        val draftKey = key
        key(draftKey) {
            OutlinedTextField(drafts[draftKey] ?: TextFieldValue(), { drafts[draftKey] = it },
                Modifier.fillMaxWidth().padding(horizontal=6.dp),maxLines=4,placeholder={Text(t("vibe.message"),fontSize=14.sp)})
        }
        Row(Modifier.fillMaxWidth(),verticalAlignment=Alignment.CenterVertically) {
            VAction("@") { showScreen(Files) }
            VAction(composerProfile.ifEmpty { t("vibe.choose") },modifier=Modifier.weight(1f)) { pick("chat") }
            val mode = t(if (orchestrating) "vibe.on" else "vibe.off")
            VAction("${t("vibe.team")} $mode", orchestrating,
                Modifier.semantics { contentDescription=t("vibe.orchestrate") }) { toggleOrchestration() }
            if (running) VAction(t("vibe.stop"),true) { submit(command("stop","run" to s.run)) }
            else VAction(t("vibe.send"),true) { send() }
        }
    }
}
@Composable internal fun VibeMemory.TaskList() {
    val s=overview
    LazyColumn(Modifier.fillMaxSize()) {
        items(s.approvals) { ApprovalRequest(it) }
        items(s.tasks,key={it.id}) { job ->
            val spec=job.spec
            val label=when(job.kind) { "plan"->t("vibe.plan");"review"->t("vibe.review");"main"->t("vibe.main");else->spec.goal }
            Column(Modifier.fillMaxWidth().heightIn(min=48.dp).clickable {
                task=if(task==job.id) "" else job.id
                submit(command("task","task" to task))
            }.padding(10.dp,6.dp)) {
                Row(verticalAlignment=Alignment.CenterVertically) {
                    VStatus(job.status)
                    Text("  ${spec.id}  $label",fontSize=14.sp,fontWeight=FontWeight.SemiBold)
                }
                val wait = when (job.wait) {
                    "depends" -> t("vibe.depends")
                    "writer" -> t("vibe.writer")
                    "review" -> t("vibe.review")
                    "slots" -> t("vibe.slots")
                    else -> ""
                }
                VLabel(job.profile.profile()+"  "+spec.access+"  "+wait)
                if (spec.depends.isNotEmpty()) VLabel(spec.depends.joinToString(" + ")+" → "+spec.id,accent=true)
                if (job.status=="proposed") VAction(t("vibe.choose")) { pick("task:${job.id}") }
                if (task==job.id) {
                    Text(listOf(spec.role,spec.target,spec.paths.joinToString(),spec.done,job.cwd,job.error,job.files.joinToString()).filter(String::isNotEmpty).joinToString("\n"),fontSize=13.sp)
                    Markdown(job.result)
                    VAction(t("vibe.logs")) { go(Logs) }
                }
            }
            HorizontalDivider()
        }
        items(s.workspaces) { w -> VAction("${t("vibe.changes")} · ${w.base.take(8)}") { submit(command("git","workspace" to w.id));go(Changes) } }
    }
}
@Composable internal fun VibeMemory.AgentSettings(settings: () -> Unit) {
    val config = project?.settings
    LazyColumn(Modifier.fillMaxSize()) {
        item { VAction(t("common.settings")) { settings() } }
        if (config==null) item { VAction(t("vibe.projects")) { go(Projects) } }
        else {
            item {
                Text(t("vibe.check_hint"),Modifier.padding(10.dp),fontSize=14.sp)
                VAction(t("vibe.rename")) { confirm("vibe.rename",command("renameProject"),hint=t("vibe.name")) }
            }
            items(listOf("Codex","Claude","Agy","Grok")) { name ->
                val a=overview.agents.find { it.agent==name }
                VHeading("${if(name=="Agy") "AGY" else name}  ${a?.version.orEmpty()}  ${if(a?.active==true) t("vibe.ready") else a?.error.orEmpty()}")
                VStrip {
                    VAction(t("vibe.check")) { submit(command("probe","agent" to name)) }
                    if (a?.token!=null && a.version.isNotEmpty()) for (install in listOf(true,false)) {
                        if (!install && !a.installed) continue
                        val label=if(install) "vibe.hook" else "vibe.unhook"
                        VAction(t(label)) { confirm(label,command("hook","agent" to name,"install" to install,"token" to a.token),a.path) }
                    }
                    if (!a?.installer.isNullOrEmpty()) VAction(t("vibe.update")) { confirm("vibe.update",command("update","agent" to name),name) }
                }
            }
            item {
                VAction("${t("vibe.main")}  ${config.getField("main").profile()}",true) { pick("main") }
                (config.getField("roles") as? JsonObject)?.forEach { (name,value) ->
                    VStrip {
                        VAction("$name · ${value.profile()}") { pick("role:$name") }
                        VAction(t("vibe.delete")) { confirm("vibe.delete",command("removeRole","role" to name),name) }
                    }
                }
                VAction(t("vibe.add_role")) { pick("add") }
                for ((field,label) in listOf("orchestrate" to "vibe.orchestrate","autoPlan" to "vibe.auto_plan",
                    "isolate" to "vibe.isolate","autoApply" to "vibe.auto_apply")) {
                    val enabled=config.str(field)=="true"
                    VAction((if(enabled) "✓ " else "○ ")+t(label),enabled) {
                        confirm(if(enabled)"vibe.disable" else "vibe.enable",command("toggle","field" to field),t(label))
                    }
                }
            }
        }
    }
}
@Composable internal fun VibeMemory.ModelPicker() {
    LazyColumn(Modifier.fillMaxWidth()) {
        for (a in overview.agents.filter { it.active }) for ((model,levels) in a.models) {
            item {
                VHeading("${a.agent} · $model")
                VStrip {
                    for (level in listOf("")+levels) VAction(level.ifEmpty { t("vibe.default") }) {
                        chooseProfile(buildJsonObject {
                            put("agent",a.agent);put("model",model);put("effort",level)
                        })
                        back()
                    }
                }
            }
        }
        item { VAction(t("vibe.setup")) { go(Settings) } }
    }
}
private fun VibeEvent.matchesLog(tab: Int, query: String, source: String = ""): Boolean =
    (tab != 1 || kind in listOf("failed", "error", "conflict")) && (tab != 2 || kind != "tool") &&
        (query.isEmpty() || source.contains(query, true) || "$agent $task $kind $body".contains(query, true))

private fun VibeEvent.label() = listOf(timeOf(time), agent, kind, task.take(6)).filter(String::isNotEmpty).joinToString("  ")

@Composable private fun VibeMemory.HomeLogList() {
    val rows = homeLogRows().filter { it.event.matchesLog(homeLog, query, it.source) }
    LazyColumn(Modifier.fillMaxSize(), state = lists.getOrPut("homeLogs") { LazyListState() }) {
        if (rows.isEmpty()) item { Text(t("vibe.logs_empty"), Modifier.padding(12.dp), fontSize = 14.sp) }
        items(rows, key = { it.key }) { row ->
            Column(Modifier.fillMaxWidth().heightIn(min=48.dp)
                .clickable(role = Role.Button) { openHomeLog(row) }.padding(horizontal=12.dp, vertical=6.dp)) {
                Text(row.source, fontSize=14.sp, fontWeight=FontWeight.SemiBold, maxLines=2, overflow=TextOverflow.Ellipsis)
                VLabel(row.event.label(), accent=true)
                Text(row.event.body, fontFamily=FontFamily.Monospace, fontSize=12.sp,
                    lineHeight=17.sp, maxLines=2, overflow=TextOverflow.Ellipsis)
            }
            HorizontalDivider()
        }
    }
}

@Composable internal fun VibeMemory.LogView(docked: Boolean = false) {
    val home = onHome
    val tab = if (home) homeLog else log
    VStrip {
        listOf("vibe.logs","vibe.problems","vibe.history").forEachIndexed { i,label ->
            VAction(t(label),tab==i) { if (home) homeLog=i else log=i }
        }
        if(!home && task.isNotEmpty()) VAction(t("vibe.all")) { task="" }
        if (docked) {
            VAction(t("vibe.expand")) { go(if (home) HomeLogs else Logs) }
            VAction(t("vibe.close_panel")) { if (home) homeLogPanel = false else logPanel = false }
        }
    }
    if (home) {
        HomeLogList()
        return
    }
    LazyColumn(Modifier.fillMaxSize(), state=lists.getOrPut("log:$key") { LazyListState() }) {
        if (overview.older) item { VAction(t("vibe.more")) { submit(command("older")) } }
        items(overview.events.filter {
            (task.isEmpty() || it.task==task) && it.matchesLog(tab, query)
        }) {
            VLabel(it.label(),Modifier.padding(horizontal=8.dp),true)
            SelectionContainer { Text(it.body,Modifier.padding(horizontal=8.dp),fontFamily=FontFamily.Monospace,fontSize=12.sp,lineHeight=17.sp) }
        }
    }
}
@Composable internal fun VibeMemory.TerminalPane(model: AppModel,prefs: Preferences) {
    val io = rememberCoroutineScope()
    val tabs by model.connections.collectAsState()
    val attached = terminals[scope].orEmpty().filter { it in tabs }
    val current = currentTerminal(tabs)
    var opening by remember { mutableStateOf(false) }
    VStrip {
        VAction(t("vibe.terminal")) {
            val source=clients[host]
            val path=project?.path
            val target=scope
            if (!opening && path!=null && source!=null && overview.connected && pending==null) {
                val generation=source.generation
                opening=true
                io.launch {
                    try {
                        val name="dgl-project-"+java.util.UUID.randomUUID().toString().take(12)
                        val sid=source.openPreset(name,path,generation)
                        val tab=if (sid!=null && target==scope && screen==Terminal)
                            model.openSession(source,sid,expectedGeneration=generation) else null
                        if (tab!=null) {
                            terminals[target]=terminals[target].orEmpty()+tab
                            terminal=tab
                        } else warning=t("vibe.uncertain")
                    } catch (cancelled:kotlinx.coroutines.CancellationException) { throw cancelled }
                    catch (_: Exception) { warning=t("vibe.uncertain") }
                    finally { opening=false }
                }
            }
        }
        attached.forEachIndexed { i,client ->
            VAction(">_ ${i+1}",client===current) { terminal=client;model.selectConnection(client) }
        }
    }
    current?.let { client ->
        LaunchedEffect(client) {
            if (screen == Terminal && currentTerminal(model.connections.value) === client &&
                model.selected.value !== client) model.selectConnection(client)
        }
        SideEffect { model.visibleConnections = setOf(client) }
        key(client) { ConnectionScreen(client,prefs,model,{},inputAllowed = { screen==Terminal && model.selected.value === client }) }
    }
}
