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
import androidx.compose.ui.text.font.*
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.serialization.json.*
import kotlinx.coroutines.launch

private val VibeMemory.running get() = overview.status in listOf("running","waiting","stopping")
private fun VibeMemory.pick(value: String) { picker = value; go(Models) }

@Composable internal fun VibeMemory.ApprovalRequest(a: VibeApproval) {
    val label = when (a.kind) {
        "question" -> "vibe.question"
        "plan" -> "vibe.plan"
        "limit" -> "vibe.limit"
        "permission" -> "vibe.permission"
        else -> { Text(t("vibe.protocol")); return }
    }
    val agent = overview.tasks.find { it.id == a.task }?.profile?.str("agent").orEmpty()
    Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer).padding(horizontal=10.dp,vertical=5.dp)) {
        VLabel("◆  ${t(label)}  $agent",accent=true)
        SelectionContainer { Text(a.body, fontSize=13.sp, fontFamily=FontFamily.Monospace) }
        VStrip {
            fun choice(answer: Boolean) = command("decide", "approval" to a.id,"revision" to a.revision,"answer" to answer)
            VAction(t("vibe.decline")) { submit(choice(false)) }
            if (a.kind == "question") VAction(t("vibe.answer"),true) {
                confirm("vibe.answer", choice(true), context = a.body, hint = t("vibe.answer"))
            }
            else VAction(t("vibe.approve"),true) { submit(choice(true)) }
            if (a.kind in listOf("plan","limit")) VAction(t("vibe.revise")) {
                confirm("vibe.revise",command("revise","approval" to a.id,"revision" to a.revision),hint=t("vibe.message"))
            }
        }
    }
}

@Composable internal fun VibeMemory.Conversation() {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // Insets, the log dock and split windows can leave less than two rows above the IME.
        val height = maxHeight
        Column(Modifier.fillMaxSize()) { ConversationContent(height) }
    }
}

@Composable private fun VibeMemory.ConversationContent(height: Dp) {
    val s = overview
    val list = lists.getOrPut(key) { LazyListState() }
    val pending = s.approvals.size
    LaunchedEffect(pending, screen) { if (pending == 0 && screen == Approval) back() }
    val inline = height < 180.dp || (reference?.key == key && height < 240.dp)
    if (!inline) Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainerLow)) {
        VAction("${t("vibe.tasks")} ${s.tasks.count { it.status=="done" }}/${s.tasks.size}",modifier=Modifier.weight(1f)) { go(Tasks) }
        VAction("${t("vibe.approval")} $pending",pending>0,Modifier.weight(1f)) { if (pending>0) go(Approval) else go(Tasks) }
        VAction("${t("vibe.diff")} ${maxOf(s.git.str("count").toIntOrNull() ?: 0, s.workspaces.count { it.status=="review" })}",modifier=Modifier.weight(1f)) { showScreen(Changes) }
    }
    Column(Modifier.fillMaxSize()) {
        val messages = remember(s.messages, query) {
            if (query.isEmpty()) s.messages else s.messages.filter { it.body.contains(query, true) }
        }
        val actions = !running && chat != null
        val tail = messages.size + pending + listOf(s.older, s.messages.isEmpty(), actions).count { it }
        var following by remember(key) { mutableStateOf(!list.canScrollForward) }
        LaunchedEffect(list) {
            snapshotFlow { list.isScrollInProgress to list.canScrollForward }.collect { (scrolling,more) ->
                if (scrolling || !more) following = !more
            }
        }
        // Follow the end marker even when the final block is taller than the viewport.
        LaunchedEffect(list, tail, messages.lastOrNull(), s.approvals) {
            if (following && !list.isScrollInProgress) list.scrollToItem(tail)
        }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(),state=list,contentPadding=PaddingValues(vertical=4.dp)) {
            if (s.older) item { VAction(t("vibe.more")) { following=false;submit(command("older")) } }
            if (s.messages.isEmpty()) item {
                Text(t(if (composerProfile.isEmpty()) "vibe.start" else "vibe.first_message"),Modifier.padding(10.dp))
                VAction(t("vibe.setup")) { go(Settings) }
            }
            items(messages, key={ it.seq }) { msg ->
                if (msg.role == "failed") {
                    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)) {
                        Text("${t("vibe.failed")}  ${msg.agent}  ${timeOf(msg.time)}",
                            fontSize = 13.sp, color = MaterialTheme.colorScheme.error)
                        Text(msg.body, fontSize = 14.sp)
                    }
                } else if (msg.role=="tool") {
                    val expanded = toolExpanded(msg.seq)
                    val summary = msg.body.lineSequence().first().take(180)
                    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp)) {
                        Text("${if (expanded) "▾" else "▸"}  ${t("vibe.tools")}  $summary",
                            Modifier.fillMaxWidth().heightIn(min = 48.dp)
                                .clickable(role = Role.Button) { toggleTool(msg.seq) }.padding(vertical = 12.dp),
                            fontSize = 12.sp, fontFamily = FontFamily.Monospace, maxLines = 1,
                            overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        if (expanded) OutputBlock(t("vibe.tools"), msg.body, tool = true)
                    }
                } else Column(Modifier.fillMaxWidth().padding(horizontal=12.dp,vertical=6.dp)) {
                    VLabel((if (msg.isUserAction) t("vibe.you") else msg.agent.ifEmpty { t("vibe.main") }) +
                        "  " + timeOf(msg.time) + if (msg.streaming) " …" else "",accent=!msg.isUserAction)
                    Markdown(msg.body, msg.blocks, msg.links)
                }
            }
            items(s.approvals,key={it.id}) { ApprovalRequest(it) }
            if (actions) item {
                VStrip {
                    if (s.status == "failed") VAction(t("vibe.setup")) { go(Settings) }
                    s.restartRequest()?.let { request ->
                        VAction(t("vibe.restart")) { confirm("vibe.restart", request, t("vibe.restart_hint")) }
                    }
                    VAction(t("vibe.rename")) { confirm("vibe.rename",command("rename"),hint=t("vibe.name")) }
                    VAction(t(if(chat?.archived==1) "vibe.resume" else "vibe.archive")) { submit(command("archive")) }
                    VAction(t("vibe.delete")) { confirm("vibe.delete",command("delete"),chat?.name.orEmpty()) }
                }
            }
            item { Spacer(Modifier.height(1.dp)) }
        }
        val focus = remember(key) { FocusRequester() }
        val primary: @Composable () -> Unit = {
            if (running) VAction(t("vibe.stop"),true) { submit(command("stop","run" to s.run)) }
            else VAction(t("vibe.send"),true) { send() }
        }
        // Keep the field in the same composition slot across rotations and inset animations.
        key(key) { DraftField(focus, inline, height < 280.dp, primary) }
        if (!inline) Row(Modifier.fillMaxWidth(),verticalAlignment=Alignment.CenterVertically) {
            VAction("@", modifier = Modifier.semantics { contentDescription = t("vibe.reference") }) {
                if (startReference()) focus.requestFocus()
            }
            VAction(composerProfile.ifEmpty { t("vibe.choose") },modifier=Modifier.weight(1f)) { pick("chat") }
            val mode = t(if (orchestrating) "vibe.on" else "vibe.off")
            VAction("${t("vibe.team")} $mode", orchestrating,
                Modifier.semantics { contentDescription=t("vibe.orchestrate") }) { toggleOrchestration() }
            primary()
        }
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
    if (staleAssignment) {
        Text(t("vibe.stale"), Modifier.padding(12.dp))
        VAction(t("vibe.previous")) { back() }
        return
    }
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
@Composable internal fun VibeMemory.TerminalPane(model: AppModel,prefs: Preferences) {
    val io = rememberCoroutineScope()
    val tabs by model.connections.collectAsState()
    val attached = terminals[scope].orEmpty().filter { it in tabs }
    val current = currentTerminal(tabs)
    var opening by remember { mutableStateOf(false) }
    VStrip {
        VAction(t("vibe.terminal")) {
            val source=source(host)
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
