package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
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

private fun VibeMemory.pick(value: String) { picker = value; go(Models) }

internal fun startHint(profile: String, state: VibeHostOverview?) = t(when {
    profile.isNotEmpty() -> "vibe.first_message"
    state != null && state.checkingAgents.isNotEmpty() && state.agents.none { it.selectable } -> "vibe.discovering"
    else -> "vibe.start"
})

@Composable internal fun VibeMemory.ApprovalRequest(a: VibeApproval) {
    val label = when (a.kind) {
        "question" -> "vibe.question"
        "plan" -> "vibe.plan"
        "proposal" -> "vibe.proposal"
        "limit" -> "vibe.limit"
        "permission" -> "vibe.permission"
        else -> { Text(t("vibe.protocol")); return }
    }
    val agent = overview.tasks.find { it.id == a.task }?.profile?.str("agent").orEmpty()
    val colors = MaterialTheme.colorScheme
    val enabled = canSubmit && !archived
    VGroup(Modifier.padding(horizontal = VibeInset, vertical = 4.dp), edge = colors.primary) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            UiGlyph(if (a.kind == "question") UiIcons.question else UiIcons.approval)
            Text("${t(label)}  $agent", fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = colors.primary)
        }
        if (a.kind == "question" && a.form != null) {
            QuestionCard(a, a.form, enabled)
            return@VGroup
        }
        SelectionContainer { Text(a.body, fontSize = 13.sp, lineHeight = 19.sp, fontFamily = FontFamily.Monospace) }
        fun choice(answer: Boolean) = command("decide", "approval" to a.id, "revision" to a.revision, "answer" to answer)
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            VAction(t("vibe.decline"), enabled = enabled) { submit(choice(false)) }
            if (a.kind == "question") VAction(t("vibe.answer"), true, enabled = enabled) {
                confirm("vibe.answer", choice(true), context = a.body, hint = t("vibe.answer"))
            }
            else VAction(t(if (a.kind == "proposal") "vibe.start_work" else "vibe.approve"), true, enabled = enabled) {
                submit(choice(true))
            }
            if (a.isPlan) VAction(t("vibe.revise"), enabled = enabled) {
                confirm("vibe.revise", command("revise", "approval" to a.id, "revision" to a.revision), hint = t("vibe.message"))
            }
        }
    }
}

@Composable private fun RowScope.ChatShortcut(label: String, highlight: Boolean = false, click: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Box(Modifier.weight(1f).heightIn(min = VibeTarget)
        .background(if (highlight) colors.secondaryContainer else colors.surfaceContainer)
        .clickable(role = Role.Button, onClick = click).padding(horizontal = 2.dp),
        contentAlignment = Alignment.Center) {
        Text(label, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 2, overflow = TextOverflow.Ellipsis,
            fontWeight = FontWeight.SemiBold, color = if (highlight) colors.primary else colors.onSurface)
    }
}

/** Only toggle the exact chat and state the action was shown for. */
private fun VibeMemory.archiveAction(): () -> Unit {
    val target = key
    val connection = source(host)
    val generation = connection?.generation
    val version = overview.version
    val wasArchived = archived
    return {
        if (key == target && connection === source(host) && connection?.generation == generation && archived == wasArchived)
            submit(command("archive"), version)
        else warning = t("vibe.stale")
    }
}

@Composable private fun VibeMemory.ChatMenu() {
    var menu by remember(key) { mutableStateOf(false) }
    Box {
        VIcon(UiIcons.more, t("vibe.chat_actions"), menu) { menu = true }
        DropdownMenu(menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(text = { Text(t("vibe.rename")) }, onClick = {
                menu = false
                confirm("vibe.rename", command("rename"), hint = t("vibe.name"))
            })
            val toggle = archiveAction()
            DropdownMenuItem(text = { Text(t(if (archived) "vibe.resume" else "vibe.archive")) }, onClick = {
                menu = false
                toggle()
            })
            DropdownMenuItem(text = { Text(t("vibe.delete"), color = MaterialTheme.colorScheme.error) }, onClick = {
                menu = false
                confirm("vibe.delete", command("delete"), chat?.name.orEmpty())
            })
        }
    }
}

/** Resume stays away from Send, so a second tap cannot send the kept draft. */
@Composable private fun VibeMemory.ArchivedBar() {
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.secondaryContainer).padding(start = VibeInset),
        verticalAlignment = Alignment.CenterVertically) {
        VAction(t("vibe.resume"), true, enabled = canSubmit, click = archiveAction())
        Column(Modifier.weight(1f).padding(horizontal = VibeInset)) {
            VLabel(t("vibe.archived"))
            if (hasDraft(key)) VLabel(drafts.getValue(key).text)
        }
        VAction(t("vibe.send"), enabled = false, modifier = Modifier.widthIn(max = 96.dp)) {}
    }
}

@Composable internal fun VibeMemory.Conversation(
    enterSends: Boolean, yolo: Boolean = false, onYoloChange: (Boolean) -> Unit = {}, onEnterSendsChange: (Boolean) -> Unit,
) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // Insets, the log dock and split windows can leave less than two rows above the IME.
        val height = maxHeight
        val width = maxWidth
        Column(Modifier.fillMaxSize()) {
            ConversationContent(width, height, enterSends, onEnterSendsChange) { YoloChip(yolo, onYoloChange) }
        }
    }
}

/** A side question and its answer stand out from the work they run beside. */
@Composable internal fun AsideTag() = Text("/btw", Modifier.background(MaterialTheme.colorScheme.secondaryContainer)
    .padding(horizontal = 6.dp, vertical = 1.dp), fontSize = 12.sp, lineHeight = 17.sp, maxLines = 1,
    fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.primary)

@Composable internal fun DeliveryLabel(message: VibeMessage, connected: Boolean) {
    val delivery = message.delivery(connected)
    val lost = message.state == "unsent" || message.state == "unsure"
    if (delivery.isNotEmpty()) Text(t(delivery), fontSize = 12.sp, lineHeight = 17.sp, maxLines = 1,
        color = if (lost) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
}

/** Shown while a side question is typed, because it goes somewhere else than every other message. */
@Composable internal fun VibeMemory.AsideHint() {
    if (asideQuestion(drafts[key]?.text.orEmpty()) == null) return
    Row(Modifier.fillMaxWidth().padding(8.dp, 6.dp, 8.dp, 0.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        UiGlyph(UiIcons.info, Modifier.requiredSize(16.dp), MaterialTheme.colorScheme.onSurfaceVariant)
        Text(t(if (chat == null) "vibe.aside_first" else "vibe.aside_hint"), Modifier.weight(1f), fontSize = 12.sp,
            lineHeight = 17.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** Finished tools stay in the background. Only their mark tells them apart. */
@Composable internal fun ToolRow(
    msg: VibeMessage, author: String, state: String, authorWidth: Dp, expanded: Boolean = false, toggle: (() -> Unit)? = null,
) {
    val summary = msg.body.lineSequence().first().take(180)
    val colors = MaterialTheme.colorScheme
    val muted = colors.onSurfaceVariant
    val status = statusStyle(state)
    // The tab's shorter "Approval" would read as already approved here.
    val label = if (state == "waiting") t("vibe.waiting") else status?.let { t(it.second) }.orEmpty()
    val color = when (state) {
        "failed" -> colors.error
        "running", "waiting" -> colors.primary
        else -> muted
    }
    val spoken = listOf(t("vibe.tools"), summary, author, label).filter(String::isNotEmpty).joinToString("  ")
    @Composable fun text(value: String, modifier: Modifier = Modifier, tint: Color = muted, font: FontFamily? = null) =
        Text(value, modifier, fontSize = 11.sp, lineHeight = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = tint, fontFamily = font)
    val control = if (toggle == null) Modifier else Modifier.clickable(role = Role.Button, onClick = toggle)
    Row(Modifier.fillMaxWidth().heightIn(min = 26.dp).then(control)
        .semantics { contentDescription = spoken },
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        if (toggle != null) UiGlyph(if (expanded) UiIcons.chevronDown else UiIcons.chevronRight, Modifier.requiredSize(14.dp), muted)
        text(status?.first.orEmpty(), Modifier.width(12.dp), color)
        text(summary, Modifier.weight(1f), font = FontFamily.Monospace)
        if (state != "done" && label.isNotEmpty()) text(label, tint = color)
        if (author.isNotEmpty() && !expanded) Row(Modifier.widthIn(max = authorWidth), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            AgentLogo(msg.agent, 12.dp)
            text(author)
        }
    }
    if (author.isNotEmpty() && expanded) Row(Modifier.padding(start = 18.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        AgentLogo(msg.agent, 12.dp)
        Text(author, fontSize = 12.sp, lineHeight = 16.sp, color = muted)
    }
}

@Composable private fun VibeMemory.ConversationContent(
    width: Dp, height: Dp, enterSends: Boolean, onEnterSendsChange: (Boolean) -> Unit, permission: @Composable () -> Unit,
) {
    val s = overview
    val list = lists.getOrPut(key) { LazyListState() }
    val approvalCount = s.approvals.size
    LaunchedEffect(approvalCount, popup) { if (approvalCount == 0 && popup == Approval) dismissPopup() }
    val colors = MaterialTheme.colorScheme
    val progress = s.progress.takeIf { s.connected }
    val sending = progress?.phase == "vibe.sending"
    val scale = LocalDensity.current.fontScale.coerceAtLeast(1f)
    // One row has to hold every control, with Stop beside Send during a request.
    val narrow = width < 600.dp * scale
    // Reserve the second toolbar row, progress and reference suggestions before
    // deciding how many lines fit above the keyboard.
    val available = height - (if (narrow) VibeTarget else 0.dp) - (if (progress != null || archived) VibeTarget else 0.dp) -
        (if (reference?.key == key) 68.dp else 0.dp)
    val inline = available < 192.dp * scale
    val short = available < 280.dp * scale
    if (!inline) {
        Row(Modifier.fillMaxWidth().background(colors.surfaceContainer), verticalAlignment = Alignment.CenterVertically) {
            ChatShortcut("${t("vibe.tasks")} ${s.tasks.count { it.status=="done" }}/${s.tasks.size}") { showScreen(Tasks) }
            VerticalDivider(Modifier.height(24.dp))
            ChatShortcut("${t("vibe.approval")} $approvalCount", approvalCount > 0) { if (approvalCount > 0) go(Approval) else showScreen(Tasks) }
            VerticalDivider(Modifier.height(24.dp))
            val changes = maxOf(s.git.str("count").toIntOrNull() ?: 0, s.workspaces.count { it.status == "review" })
            ChatShortcut("${t("vibe.diff")} $changes") { showScreen(Changes) }
            if (!running && chat != null) ChatMenu()
        }
        HorizontalDivider()
        // On short phones the three usage lines can squeeze Stop and Send below 48dp.
        if (!tabs.wide && !short && s.usage.isNotEmpty()) {
            UsageStrip(host)
            HorizontalDivider()
        }
    }
    Column(Modifier.fillMaxSize()) {
        val rows = remember(s.messages, query, unfoldedTools, expandedTools) {
            vibeChatRows(s.messages, query, unfoldedTools, expandedTools)
        }
        val start = s.messages.isEmpty() && !sending && !running
        val finished = !sending && query.isEmpty() && s.status in listOf("done", "stopped")
        val actions = !sending && !running && chat != null && (s.status == "failed" || s.restartRequest() != null)
        val tail = rows.size + approvalCount + listOf(s.older, start, finished, actions).count { it }
        var following by remember(key) { mutableStateOf(!list.canScrollForward) }
        LaunchedEffect(list) {
            snapshotFlow { list.isScrollInProgress to list.canScrollForward }.collect { (scrolling,more) ->
                if (scrolling || !more) following = !more
            }
        }
        // Follow the end marker even when the final block is taller than the viewport.
        LaunchedEffect(list, tail, rows.lastOrNull(), s.approvals, progress != null) {
            if (following && !list.isScrollInProgress) list.scrollToItem(tail)
        }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(),state=list,contentPadding=PaddingValues(vertical=4.dp)) {
            if (s.older) item {
                VAction(t("vibe.more"), modifier = Modifier.padding(horizontal = VibeInset)) {
                    following = false
                    submit(command("older"))
                }
            }
            if (start) item {
                VGroup(Modifier.padding(VibeInset)) {
                    Text(startHint(composerProfile, s))
                    VAction(t("vibe.setup")) { go(Settings) }
                }
            }
            items(rows, key = { it.id }) { row ->
                if (row is VibeChatRow.Tools) {
                    Box(Modifier.padding(horizontal = VibeInset)) {
                        ToolGroup(row, s.connected) {
                            following = false
                            toggleGroup(row)
                        }
                    }
                    return@items
                }
                val msg = (row as VibeChatRow.Message).message
                if (msg.role == "failed") {
                    VGroup(Modifier.padding(VibeInset, 4.dp), edge = colors.error) {
                        Text("${t("vibe.failed")}  ${msg.author}  ${timeOf(msg.time)}",
                            fontSize = 13.sp, color = MaterialTheme.colorScheme.error)
                        Text(msg.body, fontSize = 14.sp)
                    }
                } else if (msg.role == "fallback") {
                    VGroup(Modifier.padding(VibeInset, 4.dp), edge = colors.primary) {
                        VLabel("${t("vibe.agent")}  ${timeOf(msg.time)}")
                        Text(msg.body, fontSize = 14.sp, lineHeight = 20.sp)
                    }
                } else if (msg.exchange != null && !msg.isAside) {
                    Exchange(msg, msg.exchange)
                } else if (msg.role=="tool") {
                    val expanded = toolExpanded(msg.seq)
                    Column(Modifier.fillMaxWidth().padding(horizontal = VibeInset)) {
                        ToolRow(msg, msg.toolAuthor(s.tasks), msg.toolState(s.connected), width * 0.45f, expanded) { toggleTool(msg.seq) }
                        if (expanded) OutputBlock(t("vibe.tools"), msg.body, tool = true)
                    }
                } else {
                    val edge = if (msg.state == "failed") colors.error else colors.primary
                    val surface = when {
                        msg.isUserAction -> Modifier.background(colors.surfaceContainer)
                        msg.isAside -> Modifier.background(colors.surfaceContainer)
                            .drawBehind { drawLine(edge, Offset.Zero, Offset(0f, size.height), 4.dp.toPx()) }
                        else -> Modifier
                    }
                    Column(Modifier.fillMaxWidth().padding(VibeInset, 4.dp).then(surface).padding(VibeInset, 6.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            val name = if (msg.isUserAction) t("vibe.you") else msg.author.ifEmpty { t("vibe.main") }
                            if (!msg.isUserAction) AgentLogo(msg.agent)
                            if (msg.isAside) AsideTag()
                            Text(name + if (msg.streaming) " …" else "", Modifier.weight(1f), fontSize = 13.sp,
                                lineHeight = 18.sp, fontWeight = FontWeight.SemiBold,
                                color = if (msg.isUserAction) colors.onSurfaceVariant else colors.primary)
                            DeliveryLabel(msg, s.connected)
                            VLabel(timeOf(msg.time))
                        }
                        msg.exchange?.question?.takeIf(String::isNotEmpty)?.let { VLabel(it) }
                        Markdown(msg.body, msg.blocks, msg.links)
                    }
                }
            }
            items(s.approvals,key={it.id}) { ApprovalRequest(it) }
            if (finished) item {
                Box(Modifier.padding(VibeInset, 4.dp).semantics { liveRegion = LiveRegionMode.Polite }) {
                    VStatus(s.status)
                }
            }
            if (actions) item {
                VStrip {
                    if (s.status == "failed") VAction(t("vibe.setup")) { go(Settings) }
                    s.restartRequest()?.let { request ->
                        VAction(t("vibe.restart")) { confirm("vibe.restart", request, t("vibe.restart_hint")) }
                    }
                }
            }
            item { Spacer(Modifier.height(1.dp)) }
        }
        if (archived) {
            // Remove both editors from the IME and accessibility trees, retaining the draft in memory.
            ArchivedBar()
            return@Column
        }
        if (progress != null) ChatProgress(progress, height)
        val focus = remember(key) { FocusRequester() }
        val button = if (inline) Modifier.width(64.dp) else Modifier.widthIn(min = 64.dp, max = 96.dp)
        val stop: @Composable () -> Unit = {
            if (running) VAction(t("vibe.stop"), modifier = button, style = VActionStyle.Danger, enabled = canSubmit) {
                submit(command("stop", "run" to s.run))
            }
        }
        // Send never moves, so a second tap on it cannot stop the work that the first one started.
        val primary: @Composable () -> Unit = {
            if (inline || !narrow) stop()
            VAction(t("vibe.send"), modifier = button, style = VActionStyle.Primary,
                enabled = canSend && drafts[key]?.text?.isNotBlank() == true) { send() }
        }
        Column(Modifier.fillMaxWidth().padding(if (inline) 0.dp else 8.dp).background(colors.surfaceContainerLowest)
            .border(1.dp,colors.outlineVariant).padding(horizontal = VibeGap)) {
            // Keep the field in the same composition slot across rotations and inset animations.
            key(key) {
                if (!short) AsideHint()
                DraftField(focus, inline, short, narrow, enterSends, onEnterSendsChange,
                    primary, permission, inlinePaths = width >= 320.dp) {
                    VAction("@", modifier = Modifier.semantics { contentDescription = t("vibe.reference") }) {
                        if (startReference()) focus.requestFocus()
                    }
                    // Stop is measured first and keeps its size. What does not fit beside it scrolls.
                    ComposerChips(Modifier.weight(1f), scroll = narrow && fastChoices.isNotEmpty()) { model ->
                        Box(model) {
                            VAction(composerProfile.ifEmpty { t("vibe.choose") }, maxLines = 2) { pick("chat") }
                        }
                        FastChip()
                        // It decides how the next request starts, so it has no meaning during one.
                        if (!running) PlanChip()
                        TeamChip(narrow)
                    }
                    if (narrow) stop()
                }
            }
        }
    }
}

@Composable private fun ComposerChips(modifier: Modifier, scroll: Boolean, content: @Composable RowScope.(Modifier) -> Unit) {
    if (!scroll) Row(modifier, verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(VibeGap)) { content(Modifier.weight(1f)) }
    else BoxWithConstraints(modifier) {
        val scale = LocalDensity.current.fontScale.coerceAtLeast(1f)
        // The Fast button behind it stays in view without scrolling.
        val room = maxOf(maxWidth - VibeGap - VibeTarget - 8.dp * scale, VibeTarget)
        val model = Modifier.widthIn(max = maxOf(maxWidth * 0.45f, VibeTarget * 2 * scale).coerceAtMost(room))
        Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(VibeGap)) { content(model) }
    }
}

@Composable internal fun VibeMemory.AgentSettings(
    settings: () -> Unit, narrow: Boolean, yolo: Boolean = false, onYoloChange: (Boolean) -> Unit = {},
) {
    val chosen = category ?: VibeCategory.Agents.takeUnless { narrow }
    val switches = chosen == VibeCategory.Collaboration || chosen == VibeCategory.Git
    val config = project?.settings.takeUnless { onHome || (loadingPage && !switches) }
    Row(Modifier.fillMaxSize()) {
        if (!narrow || chosen == null) Column((if (narrow) Modifier.weight(1f) else Modifier.width(184.dp))
            .verticalScroll(rememberScrollState()).padding(4.dp)) {
            for (item in VibeCategory.entries) VAction(t(item.title),chosen == item,Modifier.fillMaxWidth(),maxLines=2) {
                showCategory(item)
            }
            VAction(t("common.settings"),modifier=Modifier.fillMaxWidth(),click=settings)
        }
        if (chosen != null) key(chosen) {
            val scroll = rememberScrollState()
            val copying = setupImport
            if (modelsOverSettings) {
                Box(Modifier.weight(1f)) { ModelPicker() }
            } else if (copying != null) {
                Box(Modifier.weight(1f)) { SetupImportPage(copying, narrow) }
            } else Column(Modifier.weight(1f).verticalScroll(scroll).padding(VibeInset),
                verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(t(chosen.title),fontWeight=FontWeight.SemiBold,fontSize=15.sp)
                if (config == null) VAction(t("vibe.projects")) { go(Projects) }
                else when (chosen) {
                    VibeCategory.Agents -> {
                        SettingsGroup(null) { YoloToggle(yolo, onYoloChange) }
                        ProjectAgentConnections()
                        VAction(t("vibe.rename")) {
                            project?.let { showProjectSheet(RenameProjectSheet(host, it.id, it.name)) }
                        }
                    }
                    VibeCategory.ModelsRoles -> {
                        VAction(t("vibe.import_project"), maxLines = 2) { setupImport = SetupImport() }
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            AgentLogo(config.getField("main").str("agent"))
                            VAction("${t("vibe.main")}  ${config.getField("main").profile()}",
                                modifier = Modifier.weight(1f), maxLines = 2) { pick("main") }
                        }
                        val roles = (config.getField("roles") as? JsonObject).orEmpty()
                        roles.forEach { (name, value) -> RoleRow(name, value) }
                        if (roles.size >= 32) VLabel(t("vibe.role_limit"))
                        else VAction(t("vibe.add_role")) {
                            confirm("vibe.add_role", command("addRole"), hint = t("vibe.role"))
                        }
                        FallbackSettings(config)
                    }
                    VibeCategory.Collaboration, VibeCategory.Git -> {
                        val version = overview.version
                        val options = if (chosen == VibeCategory.Git)
                            listOf("isolate" to "vibe.isolate", "autoApply" to "vibe.auto_apply")
                        else listOf("autoPlan" to "vibe.auto_plan")
                        if (chosen == VibeCategory.Collaboration) TeamChoices(true, yolo)
                        for ((field, label) in options) {
                            val checked = config.str(field) == "true"
                            Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                                .toggleable(checked, enabled = canSubmit, role = Role.Switch) {
                                    submit(command("toggle", "field" to field), version)
                                }, verticalAlignment = Alignment.CenterVertically) {
                                Text(t(label), Modifier.weight(1f).padding(end = 8.dp), fontSize = 14.sp, lineHeight = 20.sp)
                                AccentSwitch(checked, onCheckedChange = null, enabled = canSubmit)
                            }
                        }
                        if (chosen == VibeCategory.Collaboration) CapChoices()
                    }
                }
            }
        }
    }
}

@Composable private fun VibeMemory.RoleRow(name: String, role: JsonElement) {
    VGroup {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
            AgentLogo(role.str("agent"))
            Column(Modifier.weight(1f)) {
                Text(name, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                Text(role.profile(), fontSize = 13.sp, lineHeight = 18.sp)
            }
        }
        role.str("prompt").takeIf { it.isNotEmpty() }?.let { VLabel(it) }
        FlowRow(Modifier.fillMaxWidth()) {
            VAction(t("vibe.rename")) {
                confirm("vibe.rename", command("renameRole", "role" to name), hint = t("vibe.role"))
            }
            VAction(t("vibe.change_model")) { pick("role:$name") }
            VAction(t("vibe.role_prompt")) {
                confirm("vibe.role_prompt", command("rolePrompt", "role" to name),
                    "$name\n${t("vibe.role_prompt_note")}", t("vibe.role_prompt_hint"))
            }
            VAction(t("vibe.delete"), style = VActionStyle.Danger) {
                confirm("vibe.delete", command("removeRole", "role" to name), name)
            }
        }
    }
}

@Composable private fun VibeMemory.FallbackSettings(config: JsonElement) {
    val entries = (config.getField("fallback") as? JsonArray).orEmpty()
    HorizontalDivider()
    Text(t("vibe.fallback"), fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
    Text(t("vibe.fallback_note"), fontSize = 13.sp, lineHeight = 18.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    entries.forEachIndexed { index, value ->
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("${index + 1}.  ${value.profile()}", Modifier.weight(1f), fontSize = 14.sp, lineHeight = 19.sp)
            if (index > 0) VIcon(UiIcons.arrowUp, "${t("vibe.fallback_raise")}  ${value.profile()}") {
                submit(command("raiseFallback", "index" to index))
            }
            VIcon(UiIcons.close, "${t("vibe.delete")}  ${value.profile()}") {
                submit(command("removeFallback", "index" to index))
            }
        }
    }
    // The host accepts eight, like Rust MAX_FALLBACKS.
    if (entries.size < 8) VAction(t("vibe.fallback_add")) { pick("fallback") }
}

@Composable internal fun VibeMemory.ModelPicker() {
    if (staleAssignment) {
        Text(t("vibe.stale"), Modifier.padding(12.dp))
        VAction(t("vibe.previous")) { back() }
        return
    }
    var query by remember { mutableStateOf("") }
    var category by remember { mutableStateOf("") }
    val agents = overview.agents.filter { it.selectable }
    if (agents.isEmpty()) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(VibeInset)) {
            Text(t(if (overview.checkingAgents.isEmpty()) "vibe.empty_models" else "vibe.discovering"))
            ProjectAgentConnections()
        }
        return
    }
    val found = agents.map { it to it.modelsMatching(query) }
    // A check can take the chosen agent off the list while the picker is open.
    val chosen = category.takeIf { name -> agents.any { it.agent == name } }.orEmpty()
    val shown = found.filter { (a, models) -> models.isNotEmpty() && (chosen.isEmpty() || a.agent == chosen) }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // Above a keyboard in landscape the results need the room of the categories.
        val roomy = maxHeight >= 200.dp
        Column(Modifier.fillMaxSize()) {
            OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth().padding(VibeInset, 4.dp), singleLine = true,
                placeholder = { Text(t("vibe.model_search")) }, leadingIcon = { UiGlyph(UiIcons.search) },
                trailingIcon = { if (query.isNotEmpty()) VIcon(UiIcons.close, t("vibe.model_clear")) { query = "" } })
            if (roomy) VStrip {
                VTab("${t("vibe.all")} ${found.sumOf { it.second.size }}", chosen.isEmpty()) { category = "" }
                for ((a, models) in found) VTab("${agentName(a.agent)} ${models.size}", chosen == a.agent) { category = a.agent }
            }
            LazyColumn(Modifier.weight(1f).fillMaxWidth(), key(query, chosen) { rememberLazyListState() }) {
                if (shown.isEmpty()) item { VLabel(t("vibe.model_none"), Modifier.padding(VibeInset)) }
                for ((a, models) in shown) {
                    item { VHeading(agentName(a.agent), models.size, a.agent) }
                    items(models.entries.toList()) { (model, levels) -> ModelRow(a.agent, model, levels) }
                }
                item {
                    VAction(t("vibe.agent_connections"), modifier = Modifier.padding(horizontal = VibeInset)) {
                        showCategory(VibeCategory.Agents)
                    }
                }
            }
        }
    }
}

@Composable private fun VibeMemory.ModelRow(agent: String, model: String, levels: List<String>) {
    Text(model, Modifier.padding(start = VibeInset, end = VibeInset, top = 8.dp), fontSize = 14.sp, lineHeight = 19.sp,
        fontWeight = FontWeight.SemiBold)
    FlowRow(Modifier.fillMaxWidth().padding(horizontal = VibeInset)) {
        for (level in listOf("") + levels) VAction(level.ifEmpty {
            if (levels.isEmpty()) t("vibe.use_model") else t("vibe.default")
        }) {
            val profile = buildJsonObject {
                put("agent", agent)
                put("model", model)
                put("effort", level)
            }
            if (chooseProfile(profile)) dismissPopup()
        }
    }
    HorizontalDivider()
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
                        val tab=if (sid!=null && target==scope && terminalVisible)
                            model.openSession(source,sid,expectedGeneration=generation) else null
                        if (tab!=null) {
                            attachTerminal(target, tab)
                        } else warning=t("vibe.uncertain")
                    } catch (cancelled:kotlinx.coroutines.CancellationException) { throw cancelled }
                    catch (_: Exception) { warning=t("vibe.uncertain") }
                    finally { opening=false }
                }
            }
        }
        attached.forEachIndexed { i,client ->
            VTab(">_ ${i+1}",client===current) { terminal=client;model.selectConnection(client) }
        }
    }
    current?.let { client ->
        LaunchedEffect(client) {
            if (terminalVisible && currentTerminal(model.connections.value) === client &&
                model.selected.value !== client) model.selectConnection(client)
        }
        SideEffect { model.visibleConnections = setOf(client) }
        key(client) { ConnectionScreen(client,prefs,model,{},inputAllowed = { terminalInputAllowed && model.selected.value === client }) }
    }
}
