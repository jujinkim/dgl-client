package kim.jujin.dglc

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.InternalComposeUiApi
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.platform.PlatformContext
import androidx.compose.ui.platform.PlatformTextInputMethodRequest
import androidx.compose.ui.platform.WindowInfo
import androidx.compose.ui.scene.CanvasLayersComposeScene
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.input.CommitTextCommand
import androidx.compose.ui.text.input.EditCommand
import androidx.compose.ui.text.input.FinishComposingTextCommand
import androidx.compose.ui.text.input.SetComposingRegionCommand
import androidx.compose.ui.text.input.SetComposingTextCommand
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.LocalRepository
import kim.jujin.dglc.storage.MemoryCredentialStore
import kim.jujin.dglc.ui.*
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import kotlin.test.*

// Render the shared UI into an in-memory canvas. No window or Android device is required.
internal fun inspectVibePanel(width: Int, height: Int, scale: Float = 1f, content: @Composable () -> Unit,
                              check: (List<SemanticsNode>) -> Unit) = driveVibePanel(width, height, scale, content) { check(nodes()) }

/** A rendered panel whose focused field takes the same edits as from an input method. */
internal interface VibePanel {
    fun nodes(): List<SemanticsNode>
    fun parts(): List<SemanticsNode>
    val image: ImageBitmap
    fun render()
    fun type(vararg edits: EditCommand)
    fun pointer(event: PointerEventType, at: Offset, type: PointerType, holdMillis: Long = 0)
    fun cancelPointer()
}

@OptIn(InternalComposeUiApi::class, ExperimentalComposeUiApi::class)
internal fun driveVibePanel(width: Int, height: Int, scale: Float = 1f, content: @Composable () -> Unit,
                            act: VibePanel.() -> Unit) = runTest {
    // A dialog adds its own owner above the page.
    val owners = mutableListOf<SemanticsOwner>()
    var input: PlatformTextInputMethodRequest? = null
    val windowSize = IntSize(width, height)
    val platform = object : PlatformContext by PlatformContext.Empty {
        override val windowInfo = object : WindowInfo by PlatformContext.Empty.windowInfo {
            override val containerSize = windowSize
        }
        override val semanticsOwnerListener = object : PlatformContext.SemanticsOwnerListener {
            override fun onSemanticsOwnerAppended(semanticsOwner: SemanticsOwner) { owners += semanticsOwner }
            override fun onSemanticsOwnerRemoved(semanticsOwner: SemanticsOwner) { owners -= semanticsOwner }
            override fun onSemanticsChange(semanticsOwner: SemanticsOwner) = Unit
            override fun onLayoutChange(semanticsOwner: SemanticsOwner, semanticsNodeId: Int) = Unit
        }
        override suspend fun startInputMethod(request: PlatformTextInputMethodRequest): Nothing {
            input = request
            try { awaitCancellation() } finally { if (input === request) input = null }
        }
    }
    // Run effects between frames, never synchronously inside a subcomposition's measure pass.
    val scene = CanvasLayersComposeScene(size = windowSize, density = Density(1f, scale),
        platformContext = platform, coroutineContext = coroutineContext)
    try {
        scene.setContent(content)
        val bitmap = ImageBitmap(width, height)
        val canvas = Canvas(bitmap)
        var frame = 0L
        val panel = object : VibePanel {
            override val image = bitmap
            override fun parts() = owners.last().getAllSemanticsNodes(false)
            override fun nodes() = owners.last().getAllSemanticsNodes(true)
            override fun render() = repeat(2) {
                scene.render(canvas, frame)
                frame += 16_000_000L
                testScheduler.runCurrent()
            }
            override fun type(vararg edits: EditCommand) {
                checkNotNull(input) { "No field owns the input method" }.onEditCommand(edits.toList())
                render()
            }
            @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
            override fun pointer(event: PointerEventType, at: Offset, type: PointerType, holdMillis: Long) {
                scene.sendPointerEvent(event, at, type = type, timeMillis = testScheduler.currentTime)
                if (holdMillis > 0) testScheduler.advanceTimeBy(holdMillis)
                render()
            }
            override fun cancelPointer() {
                scene.cancelPointerInput()
                render()
            }
        }
        panel.render()
        panel.act()
    } finally { scene.close() }
}

internal fun List<SemanticsNode>.vibeControl(label: String) = single { node ->
    node.config.contains(SemanticsActions.OnClick) &&
        node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true
}

class VibeWorkspaceTest {
    private fun client(id: String = "lab") = WorkspaceTest.Connection(HostProfile(id, id, "example.test", username = "test"))

    private fun splitChat(conversation: String = "first", live: () -> Boolean = { true }): VibeMemory {
        val view = VibeMemory { live() }
        view.host = "lab"
        view.bind(client())
        view.accept(view.host, VibeHostOverview(version = 1, connected = true, installed = true,
            project = "p", conversation = conversation))
        view.go(VibeScreen.Chat)
        view.tabs.resize(true, view)
        view.tabs.change(view) { it.split(it.activeGroup, SplitAxis.Horizontal, 1000f, 600f) }
        return view
    }

    @Test fun onlyChatsWhoseQuestionsAreDrawnCountAsSeen() {
        val split = splitChat()
        // The active group is empty. The chat beside it counts once its group is drawn.
        assertEquals(emptySet(), split.readableChats(true, null, open = false))
        split.tabs.showing(split.tabs.workspace.groups.keys)
        assertEquals(setOf("first"), split.readableChats(true, null, open = false))
        assertEquals(emptySet(), split.readableChats(false, null, open = false))

        val view = VibeMemory()
        view.host = "lab"
        view.accept(view.host, VibeHostOverview(connected = true, installed = true, project = "p", conversation = "first"))
        view.go(VibeScreen.Chat)
        fun shown(center: Boolean = true, right: VibeScreen? = null) = view.readableChats(center, right, open = true)
        assertEquals(setOf("first"), shown())
        assertEquals(emptySet(), shown(center = false))
        assertEquals(setOf("first"), shown(center = false, right = VibeScreen.Tasks))
        assertEquals(emptySet(), view.readableChats(true, null, open = false))
        view.go(VibeScreen.Files)
        assertEquals(emptySet(), shown(right = VibeScreen.Usage))
        assertEquals(setOf("first"), shown(right = VibeScreen.Chat))
        view.go(VibeScreen.Models)
        assertEquals(emptySet(), shown(right = VibeScreen.Chat))
        view.go(VibeScreen.Approval)
        assertEquals(setOf("first"), shown())
        view.ask("sure?") {}
        assertEquals(emptySet(), shown())
    }

    @Test fun composerReservesTouchTargetsInNarrowSplitAndInlineLayouts() {
        val profile = buildJsonObject { put("model", "long-model".repeat(30)) }
        val ready = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
            conversations = listOf(VibeConversation("c", profile = profile)),
            usage = vibeJson.decodeFromString<VibeHostOverview>(usageState).usage,
            references = VibeReferences(id = "files", paths = listOf("src/".repeat(60))))
        for (running in listOf(false, true)) {
            for ((width, height, scale) in listOf(Triple(280, 132, 1f), Triple(320, 240, 2f), Triple(320, 320, 1f), Triple(360, 460, 1.5f),
                Triple(448, 192, 1f), Triple(640, 88, 1f), Triple(840, 480, 1f))) {
                val view = VibeMemory()
                view.host = "lab"
                view.go(VibeScreen.Chat)
                view.accept(view.host, if (running) ready.copy(status = "running", progress = VibeProgress("vibe.working")) else ready)
                val draft = if (width == 320 || width == 448) "draft" else "draft @src"
                view.editDraft(view.key, TextFieldValue(draft, TextRange(draft.length)))
                view.reference = view.reference?.copy(id = "files")
                var checked = false
                var yolo = true
                inspectVibePanel(width, height, scale, { view.Conversation(false, yolo, { yolo = it }) { checked = it } }) { nodes ->
                    fun has(label: String) = nodes.any { node ->
                        node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true
                    }
                    val size = "$width x $height ($scale)"
                    val rows = has("@")
                    if (height == 320) assertFalse(has(t("vibe.usage_remaining")), size)
                    val field = nodes.single { it.config.contains(SemanticsActions.SetText) }.boundsInRoot
                    // Heights that leave one row keep only the draft and its essential controls.
                    val labels = buildList {
                        add(t("vibe.send"))
                        if (running) add(t("vibe.stop"))
                        if (rows || !running || width >= 600) add(t("vibe.enter_send"))
                        if (rows) {
                            add("${t("vibe.yolo_short")} ${t("vibe.on")}")
                            if (!running) add("${t("vibe.plan_mode")} ${t("vibe.off")}")
                        } else assertTrue(height < 460, size)
                    }
                    val controls = labels.map { nodes.vibeControl(it) }
                    val expand = nodes.single {
                        it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t("vibe.expand_draft")) == true
                    }
                    val all = controls.map { it.boundsInRoot } + field + expand.boundsInRoot
                    all.forEachIndexed { i, bounds ->
                        assertTrue(bounds.width >= 48 && bounds.height >= 48 && bounds.right <= width && bounds.bottom <= height,
                            "$size ${labels.getOrNull(i)} $bounds")
                        assertTrue(all.drop(i + 1).none(bounds::overlaps), "$size ${labels.getOrNull(i)} $bounds")
                    }
                    // With no path suggestion, leave room to type beside the expand button.
                    if ("@" !in draft) assertTrue(field.width >= 100, "$size $field")
                    assertEquals(rows && !running, has("${t("vibe.plan_mode")} ${t("vibe.off")}"))
                    val send = all.first()
                    assertTrue(all.none { it.right > send.right && it.bottom >= send.bottom }, "$size $send")
                    controls.find { it.config.getOrNull(SemanticsProperties.Role) == Role.Checkbox }?.let {
                        assertTrue(it.config[SemanticsActions.OnClick].action!!.invoke())
                        assertTrue(checked)
                    }
                    if (rows) {
                        val toggle = nodes.vibeControl("${t("vibe.yolo_short")} ${t("vibe.on")}")
                        assertEquals(t("vibe.on"), toggle.config[SemanticsProperties.StateDescription])
                        assertTrue(toggle.config[SemanticsActions.OnClick].action!!.invoke())
                        assertFalse(yolo)
                    }
                }
            }
        }
    }

    @Test fun expandedDraftKeepsSelectionAndOnlySendsToItsOriginalChat() {
        val view = VibeMemory()
        val client = client()
        view.host = client.host.id
        view.bind(client)
        val ready = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "a",
            projects = listOf(VibeProject("p", settings = vibeJson.parseToJsonElement("""{"main":{"model":"test"}}"""))))
        view.accept(view.host, ready)
        view.go(VibeScreen.Chat)
        val original = view.key
        val draft = TextFieldValue("첫 줄\n둘째 줄", TextRange(6, 4))
        view.editDraft(original, draft)
        val content: @Composable () -> Unit = { view.Conversation(false) {} }
        fun List<SemanticsNode>.button(key: String) = single {
            it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t(key)) == true
        }
        fun SemanticsNode.press() = assertTrue(config[SemanticsActions.OnClick].action!!.invoke())
        inspectVibePanel(360, 640, content = content) { it.button("vibe.expand_draft").press() }
        assertTrue(view.draftExpanded)
        assertTrue(view.readableChats(true, null, open = true).isEmpty())
        for ((width, height, scale) in listOf(Triple(320, 480, 1.6f), Triple(640, 180, 1f), Triple(1000, 680, 1f))) {
            inspectVibePanel(width, height, scale, content) { nodes ->
                val field = nodes.single { it.config.contains(SemanticsActions.SetText) }
                assertEquals(draft.selection, field.config[SemanticsProperties.TextSelectionRange])
                assertTrue(field.boundsInRoot.height > height / 2, "$width x $height ${field.boundsInRoot}")
                val close = nodes.button("common.close")
                val send = nodes.vibeControl(t("vibe.send"))
                assertTrue(close.boundsInRoot.width >= 48 && !close.boundsInRoot.overlaps(send.boundsInRoot))
                close.press()
            }
            assertFalse(view.draftExpanded)
            assertEquals(draft, view.drafts[original])
            view.expandDraft(original)
        }
        view.back()
        assertFalse(view.draftExpanded)
        assertEquals(VibeScreen.Chat, view.screen)
        view.expandDraft(original)
        view.accept(view.host, ready.copy(busy = true))
        view.send()
        assertTrue(view.draftExpanded)
        assertTrue(client.requests.isEmpty())
        view.accept(view.host, ready.copy(conversation = "b"))
        assertFalse(view.draftExpanded)
        view.expandDraft(original)
        assertFalse(view.draftExpanded)
        assertEquals(draft, view.drafts[original])
        assertNull(view.drafts[view.key])
        view.accept(view.host, ready)
        view.expandDraft(original)
        inspectVibePanel(360, 640, content = content) { it.vibeControl(t("vibe.send")).press() }
        assertFalse(view.draftExpanded)
        assertEquals(command("send", "text" to draft.text, "yolo" to false).toString(), client.requests.single())
        assertEquals(draft, view.drafts[original])
        view.accept(view.host, ready.copy(ack = "request-1"))
        assertNull(view.drafts[original])
    }

    @Test fun inactiveChatShowsItsOwnComposerAndOnlyActivatesItsGroup() {
        val view = VibeMemory()
        view.host = "lab"
        val chat = VibeConversation("chat", "Chat title", profile = buildJsonObject { put("model", "chat-model") })
        val state = VibeHostOverview(connected = true, installed = true, project = "p", conversation = chat.id,
            conversations = listOf(chat), messages = listOf(VibeMessage(seq = 1, body = "raw code block",
                blocks = listOf(VibeBlock.Code("kt", "example")), links = listOf("file.kt"))))
        view.accept(view.host, state)
        view.go(VibeScreen.Chat)
        val tabs = view.tabs
        tabs.resize(true, view)
        val left = tabs.workspace.activeGroup
        view.editDraft(view.key, TextFieldValue("read-only draft"))
        tabs.change(view) { it.split(left, SplitAxis.Horizontal, 900f, 420f) }
        view.openProject(view.host, "other", "second")
        view.pending = null
        view.accept(view.host, state.copy(project = "other", conversation = "second", conversations = emptyList(), messages = emptyList()))
        inspectVibePanel(900, 420, content = { Column { VibeGroups(view) {} } }) { nodes ->
            val labels = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            for (label in listOf(chat.name, "example", "read-only draft", "chat-model", t("vibe.read"))) assertContains(labels, label)
            for (label in listOf(t("vibe.copy_code"), "file.kt", t("vibe.send"), t("vibe.stop"))) assertFalse(label in labels)
            assertTrue(nodes.none { it.config.contains(SemanticsActions.SetText) })
            assertTrue(nodes.vibeControl(t("vibe.read")).config[SemanticsActions.OnClick].action!!.invoke())
            assertEquals(left, tabs.workspace.activeGroup)
            assertEquals(chat.id, view.pending.str("conversation"))
            assertNull(view.popup)
            assertTrue(view.pendingDrafts.isEmpty())
        }
    }

    @Test fun agentDiscoveryKeepsTheDraftAndUpdatesTheOpenPicker() {
        val view = VibeMemory()
        val state = vibeJson.decodeFromString<VibeHostOverview>("""{
            "installed":true, "connected":true, "project":"p", "projects":[{"id":"p"}],
            "checkingAgents":["Codex","Claude"],
            "agents":[{"agent":"Agy","installed":true,"error":"needs attention","models":{"old":[]}}]
        }""")
        view.host = "test"
        view.accept("test", state)
        view.go(VibeScreen.Chat)
        val draft = TextFieldValue("pending draft")
        view.drafts[view.key] = draft
        view.send()
        assertEquals(VibeScreen.Models, view.popup)
        assertEquals(listOf("Codex", "Claude"), view.overview.checkingAgents)
        assertFalse(view.overview.agents.single().selectable)
        view.accept("test", state.copy(checkingAgents=listOf("Claude"),
            agents=state.agents + VibeAgent(agent="Codex", active=true, models=mapOf("test" to emptyList()))))
        assertEquals("Codex", view.overview.agents.single { it.selectable }.agent)
        assertEquals(VibeScreen.Models, view.popup)
        view.showCategory(VibeCategory.ModelsRoles)
        view.go(VibeScreen.Models)
        assertTrue(view.modelsOverSettings)
        view.showCategory(VibeCategory.Agents)
        assertEquals(VibeScreen.Settings, view.popup)
        assertEquals(VibeCategory.Agents, view.category)
        assertFalse(view.modelsOverSettings)
        assertEquals(draft, view.drafts[view.key])
        assertTrue(view.pendingDrafts.isEmpty())
    }

    @Test fun ideDocksAdaptWithoutReplacingSavedToolsOrSplitGroups() {
        val defaults = linkedSetOf("files", "projects", "changes", "home")
        assertEquals(defaults.toList(), railOrder(defaults, emptyList()))
        assertEquals(listOf("home", "projects", "files", "changes"),
            railOrder(defaults, listOf("removed", "home", "home", "projects", "chat")))
        assertEquals(listOf("vibe.chat","vibe.files","vibe.diff","vibe.tasks","vibe.shell","common.more"), phoneLabels)
        val d = VibeDocks()
        fun layout(width: Int, screen: VibeScreen = VibeScreen.Code, keyboard: Boolean = false,
                   split: Boolean = false) = d.layout(width,680,screen,split,keyboard)
        for (w in listOf(320,390,600,839)) {
            val single = layout(w)
            assertTrue(single.center && single.phoneNav && !single.wide)
            assertNull(single.left)
            assertNull(single.right)
            assertFalse(layout(w,keyboard=true).phoneNav)
        }
        for (w in listOf(840,900,1199,1200,1240)) {
            assertNull(layout(w,VibeScreen.Chat).right)
            assertEquals(VibeScreen.Chat,layout(w).right)
            assertEquals(if (w>=1200) VibeScreen.Files else null,layout(w).left)
            assertNull(layout(w,split=true).right)
            assertNull(layout(w).bottom)
        }
        d.leftWidth = 213f
        d.explore(VibeScreen.Changes,null)
        d.inspect(VibeScreen.Tasks, layout(900).right)
        d.openBottom(VibeScreen.Logs)
        assertNull(layout(900).left)
        assertEquals(VibeScreen.Tasks, layout(900).right)
        d.explore(VibeScreen.Changes, layout(900).left)
        assertEquals(VibeScreen.Changes, layout(900).left)
        assertNull(layout(900).right)
        val previous = layout(1240)
        assertEquals(VibeScreen.Changes,previous.left)
        assertEquals(VibeScreen.Tasks,previous.right)
        assertEquals(VibeScreen.Logs,previous.bottom)
        assertNull(layout(900,keyboard=true).bottom)
        assertNull(layout(900,keyboard=true).left)
        d.trayMaximized = true
        assertFalse(layout(900).center)
        assertTrue(layout(390).center)
        d.trayMaximized = false
        assertEquals(previous,layout(1240))
        d.inspect(VibeScreen.Tasks, null)
        assertEquals(VibeScreen.Tasks, layout(900, split = true).right)
        assertTrue(layout(900, split = true).center)
        d.explore(VibeScreen.Changes, null)
        assertEquals(VibeScreen.Changes, layout(900, split = true).left)
        assertTrue(layout(900, split = true).center)
        d.inspect(VibeScreen.Tasks, previous.right)
        assertNull(layout(1240).right)
        d.revealChat()
        assertNull(layout(900).right)
        d.close(Dock.Left)
        assertEquals(VibeScreen.Chat,layout(900).right)
        assertFalse(d.layout(852,115,VibeScreen.Chat,false,true,windowHeight=390).wide)
        assertTrue(d.layout(900,250,VibeScreen.Code,false,true,windowHeight=700).wide)
        assertEquals(213f,d.leftWidth)
    }

    @Test fun phoneSectionsUseTheActiveTitleAndReturnToTheOpenFileAndDraft() = withIdeModel { model ->
        val view = VibeMemory()
        val client = client()
        view.host = client.host.id
        view.bind(client)
        val doc = VibeDocument(file = "src/main.kt", text = "hello")
        val chat = VibeConversation("c", "오늘 할 일", profile = buildJsonObject { put("model", "test") })
        val ready = VibeHostOverview(connected = true, installed = true, project = "p", conversation = chat.id,
            projects = listOf(VibeProject("p", "Workspace")), conversations = listOf(chat),
            messages = listOf(VibeMessage(1, "user", "Read the file")), detail = VibeDetail(document = doc))
        view.accept(view.host, ready)
        view.go(VibeScreen.Chat)
        val draft = TextFieldValue("다음 요청", TextRange(3))
        view.editDraft(view.key, draft)
        var manual = 0
        var settings = 0
        val content: @Composable () -> Unit = { view.Ide(model, { manual++ }, { settings++ }, {}) }
        fun SemanticsNode.press() = assertTrue(config[SemanticsActions.OnClick].action!!.invoke())
        for ((width, height, scale) in listOf(Triple(320, 640, 1f), Triple(390, 740, 2f), Triple(600, 800, 1f),
            Triple(844, 390, 1f))) {
            inspectVibePanel(width, height, scale, content) { nodes ->
                val mode = nodes.described(t("vibe.switch_manual")).single()
                val gear = nodes.described(t("common.settings")).single()
                val back = nodes.described(t("vibe.previous")).single().boundsInRoot
                val title = nodes.described("Workspace · lab").single().boundsInRoot
                assertEquals(0f, mode.boundsInRoot.left)
                assertEquals(width.toFloat(), gear.boundsInRoot.right)
                assertTrue(mode.boundsInRoot.right <= back.left && back.right <= title.left)
                assertTrue(listOf(back, title).all { it.width >= 48 && it.height >= 48 })
                assertTrue(nodes.withText(chat.name).any { it.boundsInRoot.top <= 32 })
                val buttons = nodes.filter { it.boundsInRoot.bottom == height.toFloat() &&
                    it.config.contains(SemanticsActions.OnClick) }.sortedBy { it.boundsInRoot.left }
                assertTrue(buttons.size >= 6, "$width x $height ${buttons.map { it.boundsInRoot }}")
                assertTrue(buttons.all { it.boundsInRoot.width >= 48 && it.boundsInRoot.height >= 48 })
                assertTrue(buttons.zipWithNext().all { (a,b) -> a.boundsInRoot.right <= b.boundsInRoot.left })
                assertTrue(buttons.first().config[SemanticsProperties.Selected])
                mode.press()
                gear.press()
                buttons[3].press()
            }
            assertEquals(VibeScreen.Tasks, view.screen)
            view.openSection(VibeScreen.Files)
            assertEquals(VibeScreen.Code, view.screen)
            assertEquals("src/main.kt", view.current?.base?.file)
            view.openSection(VibeScreen.Files)
            assertEquals(VibeScreen.Files, view.screen)
            view.accept(view.host, ready)
            view.openSection(VibeScreen.Chat)
            assertEquals(draft, view.drafts[view.key])
        }
        assertEquals(4, manual)
        assertEquals(4, settings)
        view.back()
        assertEquals(VibeScreen.Home, view.screen)
        inspectVibePanel(360, 640, content = content) { nodes ->
            nodes.described(t("vibe.home_logs")).single().press()
        }
        assertEquals(VibeScreen.HomeLogs, view.screen)
    }

    @Test fun phoneTitleOpensProjectsAndStartsADraftOnTheChosenHost() = withIdeModel { model ->
        val view = VibeMemory()
        val lab = client()
        val build = client("build")
        view.bind(lab)
        view.bind(build)
        val longName = "Dashboard".repeat(10)
        val state = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
            projects = listOf(VibeProject("p", "Workspace")), conversations = listOf(VibeConversation("c", "Existing")))
        // Same project ID on another host, saved before the active project with an old name.
        model.local.value = LocalState(preferences = Preferences(vibeRecent = mapOf(
            "build" to listOf(RecentProject("p", "Old name")), "lab" to listOf(RecentProject("p", "Workspace")))))
        view.host = "lab"
        view.accept("lab", state)
        val other = state.copy(projects = listOf(VibeProject("p", longName)))
        view.accept("build", other)
        val ide: @Composable () -> Unit = { view.Ide(model, {}, {}, {}) }
        fun SemanticsNode.press() = assertTrue(config[SemanticsActions.OnClick].action!!.invoke())
        inspectVibePanel(390, 800, content = ide) { nodes ->
            nodes.filter { it.boundsInRoot.top < 48 }.vibeControl(homeTitle()).press()
        }
        assertEquals(VibeScreen.Projects, view.popup)
        view.back()
        assertEquals(VibeScreen.Home, view.screen)
        view.go(VibeScreen.Chat)
        val draft = TextFieldValue("unsent", TextRange(1, 4))
        view.editDraft(view.key, draft)
        view.search = true
        view.query = "unrelated message"
        fun openPanel() {
            inspectVibePanel(390, 800, content = ide) { it.vibeControl("Existing").press() }
            assertEquals(VibeScreen.Projects, view.popup)
        }
        openPanel()
        val list: @Composable () -> Unit = { view.ProjectList(model, {}) }
        for ((width, scale) in listOf(320 to 2f, 720 to 1f)) {
            inspectVibePanel(width, 700, scale, list) { nodes ->
                val active = nodes.vibeControl("Workspace").boundsInRoot
                val existing = nodes.vibeControl("Existing").boundsInRoot
                val target = nodes.vibeControl(longName).boundsInRoot
                assertTrue(active.bottom <= existing.top && existing.bottom <= target.top)
                assertTrue(nodes.withText("Old name").isEmpty())
                val actions = nodes.withText("＋ ${t("vibe.new")}").sortedBy { it.boundsInRoot.top }
                assertEquals(2, actions.size)
                for ((row, action) in listOf(active, target).zip(actions)) {
                    val button = action.boundsInRoot
                    assertTrue(button.left >= row.right && button.center.y in row.top..row.bottom)
                    assertTrue(listOf(row, button).all { it.width >= 48 && it.height >= 48 && it.right <= width })
                }
            }
        }
        view.back()
        assertEquals("unrelated message", view.query)
        assertEquals(draft, view.drafts[view.key])
        openPanel()
        inspectVibePanel(320, 640, content = list) {
            it.described("${t("vibe.new")} · $longName · build").single().press()
        }
        assertNull(view.popup)
        assertFalse(view.search)
        assertEquals("", view.query)
        assertEquals(VibeTab(VibeScreen.Chat, "build", "p", ""), view.requestedPage)
        view.submitSelection()
        view.accept("build", other.copy(ack = "request-1", conversation = ""))
        assertTrue(view.canSubmit)
        assertEquals("build:p:", view.key)
        assertEquals(draft, view.drafts["lab:p:c"])
        assertNull(view.drafts[view.key])
        assertTrue(lab.requests.isEmpty())
        assertEquals(1, build.requests.size)
    }

    @Test fun tabletSideToolsKeepTheEmptyEditorAndSplitGroupsOnScreen() = withIdeModel { model ->
        val view = VibeMemory()
        view.host = "lab"
        val doc = VibeDocument(file = "src/main.kt", text = "hello")
        view.accept(view.host, VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
            projects = listOf(VibeProject("p", "Lab")), conversations = listOf(VibeConversation("c", "Chat title")),
            detail = VibeDetail(folder = ".", document = doc)))
        view.go(VibeScreen.Chat)
        view.tabs.resize(true, view)
        view.go(VibeScreen.Code)
        view.closeFile(view.scope to doc.file)
        val content: @Composable () -> Unit = { view.Ide(model, {}, {}, {}) }
        inspectVibePanel(1200, 740, content = content) { nodes ->
            val center = nodes.vibeControl(t("vibe.open_tree")).boundsInRoot
            val draft = nodes.single { it.config.contains(SemanticsActions.SetText) }
            assertTrue(center.left > 240 && center.right <= draft.boundsInRoot.left)
            assertEquals(2, nodes.described(t("vibe.close_panel")).size)
            assertTrue(nodes.described(t("vibe.expand")).isEmpty())
        }
        val left = view.tabs.workspace.activeGroup
        val chatTab = view.tabs.workspace.groups.getValue(left).tabs.single { view.tabs.page(it)?.screen == VibeScreen.Chat }
        view.tabs.change(view) {
            val parts = it.split(left, SplitAxis.Horizontal, 900f, 540f)
            parts.move(chatTab, parts.activeGroup)
        }
        val split = view.tabs.workspace
        view.docks.inspect(VibeScreen.Tasks, null)
        inspectVibePanel(900, 640, content = content) { nodes ->
            assertEquals(2, view.tabs.workspace.groups.size)
            assertTrue(view.tabs.background.any { it.screen == VibeScreen.Code })
            assertTrue(nodes.described(t("vibe.close_panel")).any { it.boundsInRoot.left > 450 })
            assertTrue(nodes.described(t("vibe.expand")).isEmpty())
        }
        assertEquals(split, view.tabs.workspace)
        checkTabletRails(model, content)
        assertEquals(split, view.tabs.workspace)
    }

    private fun checkTabletRails(model: AppModel, content: @Composable () -> Unit) =
        driveVibePanel(1200, 740, content = content) {
            fun icon(label: String, left: Boolean) = nodes().described(t(label)).single {
                it.config.contains(SemanticsActions.CustomActions) &&
                    (if (left) it.boundsInRoot.left == 0f else it.boundsInRoot.right == 1200f)
            }
            val files = icon("vibe.files", true).boundsInRoot.center
            val home = icon("vibe.home", true).boundsInRoot.center
            val chat = icon("vibe.chat", false).boundsInRoot.center
            val settings = icon("vibe.setup", false).boundsInRoot.center
            assertTrue(files.y < home.y && chat.y < settings.y)
            pointer(PointerEventType.Press, files, PointerType.Mouse)
            pointer(PointerEventType.Move, home, PointerType.Mouse)
            assertEquals(home, icon("vibe.files", true).boundsInRoot.center)
            assertTrue(model.local.value.preferences.androidSidebarOrder.isEmpty())
            cancelPointer()
            assertEquals(files, icon("vibe.files", true).boundsInRoot.center)
            assertTrue(model.local.value.preferences.androidSidebarOrder.isEmpty())

            pointer(PointerEventType.Press, files, PointerType.Mouse)
            pointer(PointerEventType.Move, home, PointerType.Mouse)
            pointer(PointerEventType.Release, home, PointerType.Mouse)
            assertEquals(home, icon("vibe.files", true).boundsInRoot.center)
            pointer(PointerEventType.Press, settings, PointerType.Touch, holdMillis = 700)
            pointer(PointerEventType.Move, chat, PointerType.Touch)
            pointer(PointerEventType.Release, chat, PointerType.Touch)
            assertEquals(chat, icon("vibe.setup", false).boundsInRoot.center)
            val tasks = icon("vibe.tasks", false).boundsInRoot.center
            assertTrue(icon("vibe.tasks", false).config[SemanticsProperties.Selected])
            pointer(PointerEventType.Press, tasks, PointerType.Touch)
            pointer(PointerEventType.Release, tasks, PointerType.Touch)
            assertFalse(icon("vibe.tasks", false).config.getOrNull(SemanticsProperties.Selected) == true)
            val expected = mapOf("vibeLeft" to listOf("projects", "changes", "home", "files"),
                "vibeRight" to listOf("settings", "chat", "tasks", "usage"))
            assertEquals(expected, model.repository.read().preferences.androidSidebarOrder)
            model.applyFileSettings { it.copy(preferences = Preferences(fontSize = 16)) }
            assertEquals(16, model.local.value.preferences.fontSize)
            assertEquals(expected, model.repository.read().preferences.androidSidebarOrder)
        }

    @Test fun popupAndFileLifecycleKeepTargetSelectionAndHistory() {
        val view = VibeMemory()
        view.host = "work"
        val doc = VibeDocument(file="src/a.kt",text="first line")
        view.accept("work",VibeHostOverview(project="p",conversation="c",detail=VibeDetail(document=doc)))
        view.accept("lab",VibeHostOverview(project="other"))
        view.go(VibeScreen.Chat)
        view.tabs.resize(true,view)
        view.go(VibeScreen.Code)
        val tab = view.tabs.selected
        val buffer = assertNotNull(view.current)
        buffer.editor.change(TextFieldValue(doc.text,TextRange(2,4)))
        val draft = TextFieldValue("unsent",TextRange(2))
        view.drafts[view.key]=draft
        view.go(VibeScreen.Projects)
        view.browseHost="lab"
        assertEquals("other",view.projectState.project)
        assertEquals("work:p:c",view.key)
        view.back()
        assertEquals("work",view.projectHost)
        view.go(VibeScreen.Settings)
        view.category=VibeCategory.ModelsRoles
        view.go(VibeScreen.Models)
        assertTrue(view.modelsOverSettings)
        view.back()
        assertEquals(VibeScreen.Settings,view.popup)
        assertEquals(VibeCategory.ModelsRoles,view.category)
        view.back()
        assertNull(view.popup)
        assertEquals(tab,view.tabs.selected)
        assertSame(buffer,view.current)
        assertEquals(TextRange(2,4),buffer.editor.value.selection)
        view.back()
        assertEquals(VibeScreen.Chat,view.screen)
        view.next()
        assertEquals(VibeScreen.Code,view.screen)
        view.docks.openBottom(VibeScreen.Logs)
        view.previousPage()
        assertEquals(VibeScreen.Chat,view.screen)
        assertEquals(VibeScreen.Logs,view.docks.bottom)
        view.next()
        view.closeFile(view.scope to doc.file)
        assertEquals(VibeScreen.Code,view.screen)
        assertNull(view.current)
        assertEquals(tab, view.tabs.selected)
        assertTrue(view.docks.layout(1200, 680, view.screen, false, false).center)
        view.go(VibeScreen.Chat)
        assertEquals(VibeScreen.Chat, view.tabs.selected?.screen)
        assertEquals(draft,view.drafts[view.key])
        view.go(VibeScreen.Diff)
        assertTrue(view.attach("review"))
        assertEquals(VibeScreen.Diff,view.screen)
        assertEquals("unreviewsent",view.drafts[view.key]?.text)
    }


    @Test fun splitTabsKeepChatTargetsDraftsAndLocalGeometrySeparate() {
        val directory = java.nio.file.Files.createTempDirectory("dgl-vibe-tabs").toFile()
        try {
            val repository = kim.jujin.dglc.storage.LocalRepository(directory)
            val view = VibeMemory(repository.vibeWorkspace)
            val first = VibeHostOverview(connected = true, installed = true, project = "project", conversation = "first",
                messages = listOf(VibeMessage(seq = 1, body = "private message")))
            view.host = "lab"
            view.accept("lab", first)
            view.go(VibeScreen.Chat)
            val tabs = view.tabs
            tabs.resize(true, view)
            val left = tabs.workspace.activeGroup
            val a = assertNotNull(tabs.workspace.activeTab)
            val original = assertNotNull(tabs.selected)
            view.drafts[view.key] = TextFieldValue("private draft")
            tabs.change(view) { it.split(left, SplitAxis.Horizontal, 1000f, 640f, newId = "right") }
            assertNull(tabs.selected)
            tabs.resize(false, view)
            tabs.resize(true, view)
            assertNull(tabs.selected)
            assertEquals("right", tabs.workspace.activeGroup)
            tabs.showing(setOf(left, "right"))
            view.openProject("lab", "project", "second")
            val b = assertNotNull(tabs.workspace.activeTab)
            assertNotEquals(a, b)
            assertTrue(view.loadingPage)
            view.pending = null
            assertTrue(view.loadingPage, "previous chat must remain unavailable before the snapshot changes")
            val second = first.copy(conversation = "second", messages = listOf(VibeMessage(seq = 2, body = "second")))
            view.accept("lab", second)
            assertFalse(view.loadingPage)
            view.drafts[view.key] = TextFieldValue("second draft")
            assertEquals(first.messages, tabs.snapshot(original, second)?.messages)
            tabs.change(view) { it.select(a) }
            assertEquals("first", view.pending.str("conversation"))
            assertTrue(view.loadingPage)
            view.pending = null
            view.accept("lab", first)
            assertEquals("private draft", view.drafts[view.key]?.text)
            assertEquals(b, tabs.workspace.groups.getValue("right").selected)
            tabs.resize(false, view)
            assertTrue(tabs.background.isEmpty())
            tabs.resize(true, view)
            assertEquals(a, tabs.workspace.activeTab)
            assertEquals(2, tabs.workspace.groups.size)
            assertFalse(directory.resolve("workspace-layout.json").exists())
            assertFalse(directory.resolve("vibe-layout.json").readText().contains("private"))
            val restored = repository.vibeWorkspace.read()
            assertEquals(tabs.workspace.root, restored.root)
            assertTrue(restored.groups.values.all { it.tabs.isEmpty() })
            tabs.change(view) { it.merge("right") }
            assertEquals(listOf(a,b), tabs.workspace.groups.getValue(left).tabs)
            tabs.change(view) { it.close(a) }
            assertEquals(b, tabs.workspace.activeTab)
            assertEquals("second", view.pending.str("conversation"))
            assertEquals(2, view.drafts.size)
        } finally { directory.deleteRecursively() }
    }

    @Test fun mismatchedSelectionKeepsBothTabsAndRetriesTheOriginalTarget() {
        for ((project, chat) in listOf("p" to "", "p" to "other", "other" to "wanted")) {
            val view = splitChat(chat)
            val tabs = view.tabs
            view.openProject(view.host, "p", "wanted")
            val before = tabs.workspace
            val page = assertNotNull(tabs.selected)
            view.submitSelection()
            val wrong = view.overview.copy(busy = false, project = project, conversation = chat, ack = "request-1")
            view.accept(view.host, wrong)
            view.accept(view.host, wrong.copy(version = 3))
            assertEquals(before, tabs.workspace)
            assertEquals(page, tabs.selected)
            assertTrue(view.loadingPage)
            assertFalse(view.canSubmit)
            assertFalse(view.attach("late reference"))
            view.editDraft(view.key, TextFieldValue("late edit"))
            assertTrue(view.drafts.isEmpty())
            // A failed receipt cannot become valid on a subsequent poll.
            val correct = wrong.copy(project = "p", conversation = "wanted")
            view.accept(view.host, correct)
            assertTrue(view.loadingPage)
            tabs.change(view) { it.select(assertNotNull(before.activeTab)) }
            assertEquals(page.selection(), view.pending)
            view.submitSelection()
            view.accept(view.host, correct.copy(ack = "request-2"))
            assertFalse(view.loadingPage)
            assertEquals(before, tabs.workspace)
        }
    }

    @Test fun rejectedAndFailedSelectionsIgnoreLateRepliesUntilRetried() {
        for (rejected in listOf(true, false)) {
            var live = !rejected
            val view = splitChat { live }
            val tabs = view.tabs
            val first = view.overview
            view.openProject(view.host, "p", if (rejected) "" else null)
            val page = assertNotNull(tabs.selected)
            val before = tabs.workspace
            view.submitSelection()
            if (!rejected) view.accept(view.host, first.copy(error = "failed"))
            view.accept(view.host, first.copy(conversation = "late", ack = "request-1"))
            assertEquals(before, tabs.workspace)
            assertEquals(page, tabs.selected)
            assertTrue(view.loadingPage)
            assertFalse(view.canSubmit)
            live = true
            tabs.change(view) { it.select(assertNotNull(before.activeTab)) }
            assertEquals(page.selection(), view.pending)
            view.submitSelection()
            view.accept(view.host, first.copy(conversation = if (rejected) "" else "latest",
                ack = if (rejected) "request-1" else "request-2"))
            assertFalse(view.loadingPage)
            assertEquals(view.overview.conversation, tabs.selected?.conversation)
        }
    }

    private fun List<SemanticsNode>.described(label: String) = filter { node ->
        node.config.getOrNull(SemanticsProperties.ContentDescription)?.any { label in it } == true
    }

    private val usageState = """{
        "connected":true,"installed":true,"project":"p","conversation":"c","version":4,
        "projects":[{"id":"p","revision":2,"settings":{"main":{"agent":"Codex","model":"gpt"},"roles":{},
            "fallback":[{"agent":"Claude","model":"sonnet","effort":"high"},{"agent":"Agy","model":"gemini","effort":""}]}}],
        "agents":[{"agent":"Grok","active":true,"models":{"grok":[]}}],
        "usage":[
            {"agent":"Codex","sampled":1.0,"blocked":0.0,"limits":[{"window":"five_hour","used":38.4,"resetsAt":4102444800.0,"scope":""},
                {"window":"seven_day","used":99.7,"resetsAt":null,"scope":""}],"chat":{"input":184000,"cached":121000,"output":9200}},
            {"agent":"Claude","sampled":0.0,"blocked":4102444800.0,"blockedModels":[],"limits":[]},
            {"agent":"Agy","sampled":1.0,"blocked":0.0,"limits":[{"window":"seven_day","used":4.0,"scope":"Gemini Models"},
                {"window":"seven_day","used":20.0,"scope":"Claude and GPT models"}],"week":{"input":10,"cached":4,"output":2}}],
        "checkingUsage":["Claude"]
    }"""

    @Test fun usageDropsTheResetDateAtLocalMidnight() {
        val time = java.time.LocalDateTime.of(2027, 1, 1, 0, 5).atZone(java.time.ZoneId.systemDefault())
        val limit = VibeLimit(resetsAt = time.toEpochSecond().toDouble())
        val midnight = time.toInstant().toEpochMilli() - 5 * 60_000
        assertTrue(limit.resetLabel(midnight - 1)!!.endsWith(" · 01/01 00:05"))
        assertTrue(limit.resetLabel(midnight)!!.endsWith(" · 00:05"))
    }

    @Test fun usageNamesEveryAgentAtOnceAndNeverRoundsARemainderAway() {
        val state = vibeJson.decodeFromString<VibeHostOverview>(usageState)
        val (codex, claude, agy) = state.usage
        assertEquals(listOf("62", "1"), codex.limits.map { it.percent })
        assertEquals("0", VibeLimit(used = 100.0).percent)
        assertEquals("0", VibeLimit(used = Double.NaN).percent)
        assertEquals("Claude and GPT models", agy.tightest.single().scope)
        val limits = VibeUsage(limits = listOf(VibeLimit("seven_day", scope = "a"), VibeLimit("seven_day"),
            VibeLimit("credits", scope = "b"), VibeLimit("five_hour", scope = "a"), VibeLimit("five_hour")))
        assertEquals(listOf("five_hour", "seven_day", "credits"), limits.tightest.map { it.window })
        assertEquals(listOf("five_hour", "seven_day", "afive_hour", "aseven_day", "bcredits"),
            limits.cardLimits.map { it.scope + it.window })
        val clock = java.text.SimpleDateFormat("MM/dd HH:mm", java.util.Locale.ROOT).format(java.util.Date(4_102_444_800_000L))
        assertTrue(codex.limits.first().resetLabel(0)!!.endsWith(" · $clock"))
        assertTrue(claude.retry(0)!!.endsWith(" · $clock"))
        assertNull(codex.limits.last().resetLabel(0))
        assertEquals(t("vibe.credits"), VibeLimit("credits").limit.title())
        assertEquals(60, VibeUsage(blocked = 1000.0).blockedFor(940_000))
        assertNull(VibeUsage(blocked = 1000.0).blockedFor(1_000_000))
        assertTrue(VibeUsage(blocked = 1000.0, blockedModels = listOf("gemini")).retry(0)!!.startsWith("gemini"))
        assertNotNull(claude.retry(0))
        assertEquals(VibeTokens(184000, 121000, 9200), codex.chat)
        // A host from before this feature reports nothing. That is not zero.
        assertTrue(vibeJson.decodeFromString<VibeHostOverview>("""{"connected":true}""").usage.isEmpty())

        val view = VibeMemory()
        val client = client()
        view.host = "lab"
        view.bind(client)
        view.accept(view.host, state)
        view.go(VibeScreen.Chat)
        for (width in listOf(320, 390)) inspectVibePanel(width, 720, content = { view.Conversation(false) {} }) { nodes ->
            val strip = nodes.described(t("vibe.usage") + ":").single()
            assertTrue(strip.boundsInRoot.height >= 48 && strip.boundsInRoot.right <= width)
            val spoken = strip.config[SemanticsProperties.ContentDescription].single()
            for (name in listOf("Codex", "Claude", "AGY")) assertContains(spoken, name)
            assertContains(spoken, tr("vibe.usage_left", "1"))
            assertContains(spoken, " · $clock")
            view.closePopup()
            assertTrue(strip.config[SemanticsActions.OnClick].action!!.invoke())
            assertEquals(VibeScreen.Usage, view.popup)
            assertEquals(VibeScreen.Chat, view.screen)
        }
        inspectVibePanel(390, 900, content = { view.UsagePanel("lab") }) { nodes ->
            for (name in listOf("Codex", "Claude", "AGY")) assertEquals(1, nodes.withText(name).size)
            assertEquals(1, nodes.withText(t("vibe.usage_checking")).size)
            assertEquals(1, nodes.withText(codex.chat!!.label).size)
            for (family in agy.limits) assertEquals(1, nodes.withText(family.scope).size)
        }
        // A reading leaves the controls and the draft alone.
        view.drafts[view.key] = TextFieldValue("draft")
        view.refreshUsage("lab")
        assertEquals(listOf(command("usage").toString()), client.requests)
        assertFalse(view.overview.busy)
        assertTrue(view.canSubmit)
        view.accept(view.host, state.copy(busy = true))
        view.refreshUsage("lab")
        assertEquals(1, client.requests.size)
        assertEquals("draft", view.drafts[view.key]?.text)
        view.unbind("lab")
        assertTrue(view.overview.checkingUsage.isEmpty())
    }

    @Test fun usageOpensBesideTheWorkOnWideScreensAndKeepsThePage() {
        val view = VibeMemory()
        view.host = "lab"
        view.bind(client())
        view.accept(view.host, vibeJson.decodeFromString(usageState))
        view.go(VibeScreen.Chat)
        view.tabs.resize(true, view)
        view.showUsage()
        assertNull(view.popup)
        assertEquals(VibeScreen.Usage, view.docks.layout(1240, 800, VibeScreen.Chat, false, false).right)
        assertEquals(VibeScreen.Usage, view.docks.layout(900, 800, VibeScreen.Chat, false, false).right)
        assertEquals(VibeScreen.Chat, view.screen)
        view.docks.close(Dock.Right)
        assertNull(view.docks.layout(1240, 800, VibeScreen.Chat, false, false).right)
        // Home has no project dock. It opens the usage of the host that was chosen.
        view.go(VibeScreen.Home)
        view.showUsage("other")
        assertEquals(VibeScreen.Usage to "other", view.popup to view.usageHost)
        assertEquals(VibeScreen.Home, view.screen)
    }

    @Test fun fallbackOrderIsEditedWithoutPromptsAndAChangeOfAgentShowsInChat() {
        val state = vibeJson.decodeFromString<VibeHostOverview>(usageState)
        val client = client()
        val view = VibeMemory()
        view.host = "lab"
        view.bind(client)
        view.go(VibeScreen.Chat)
        view.showCategory(VibeCategory.ModelsRoles)
        fun press(find: (List<SemanticsNode>) -> SemanticsNode) {
            view.accept(view.host, state)
            inspectVibePanel(360, 900, content = { view.AgentSettings({}, narrow = true) }) { nodes ->
                val button = find(nodes)
                assertTrue(button.boundsInRoot.height >= 48)
                assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
            }
            assertNull(view.prompt)
        }
        press { nodes ->
            assertEquals(1, nodes.withText("1.  Claude · sonnet · high").size)
            assertEquals(1, nodes.withText("2.  Agy · gemini").size)
            nodes.described(t("vibe.fallback_raise")).single()
        }
        assertEquals(command("raiseFallback", "index" to 1).toString(), client.requests.last())
        press { nodes -> nodes.described(t("vibe.delete")).first() }
        assertEquals(command("removeFallback", "index" to 0).toString(), client.requests.last())
        press { nodes -> nodes.vibeControl(t("vibe.fallback_add")) }
        assertEquals("fallback", view.picker)
        assertTrue(view.modelsOverSettings)
        view.chooseProfile(command("x", "agent" to "Grok", "model" to "grok", "effort" to ""))
        assertEquals("fallback", vibeJson.parseToJsonElement(client.requests.last()).str("picker"))
        view.dismissPopup()
        assertEquals(VibeScreen.Settings, view.popup)

        val moved = state.copy(messages = listOf(VibeMessage(3, "fallback", "Codex → Claude", "Claude")),
            tasks = listOf(VibeTask("t", kind = "main", profile = command("x", "agent" to "Claude"),
                origin = command("x", "agent" to "Codex"))))
        view.closePopup()
        view.accept(view.host, moved)
        inspectVibePanel(390, 720, content = { view.Conversation(false) {} }) { nodes ->
            assertEquals(1, nodes.withText("Codex → Claude").size)
        }
        assertTrue(view.selectTask("t") { "ok" })
        inspectVibePanel(390, 720, content = { view.TaskList() }) { nodes ->
            val label = tr("vibe.fallback_from", "Codex")
            assertTrue(nodes.any { node ->
                node.config.getOrNull(SemanticsProperties.Text)?.any { label in it.text } == true
            })
        }
    }

    private fun withIdeModel(check: (AppModel) -> Unit) {
        val directory = java.nio.file.Files.createTempDirectory("dgl-vibe-selection").toFile()
        val keys = object : KeyTools {
            override fun ed25519(): GeneratedKey = error("unused")
            override fun publicKey(credential: Credential): String = error("unused")
        }
        val model = AppModel(LocalRepository(directory), MemoryCredentialStore(), "test", keys) { _, _, _, _ ->
            error("unexpected connection")
        }
        try { check(model) } finally { model.close(); directory.deleteRecursively() }
    }

    private fun List<SemanticsNode>.withText(label: String) = filter { node ->
        node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true
    }

    private fun List<SemanticsNode>.projectsBelow(label: String): SemanticsNode {
        val hint = withText(label).single()
        // The header also has a Projects menu. Use the action below the hint.
        val button = filter { it.boundsInRoot.top >= hint.boundsInRoot.bottom }.vibeControl(t("vibe.projects"))
        assertTrue(button.boundsInRoot.height >= 48)
        return button
    }

    @Test fun rejectedSelectionCanReopenTheProjectOnPhoneAndWideScreens() = checkSelectionRetry(rejected = true)

    @Test fun mismatchedSelectionCanReopenTheProjectOnPhoneAndWideScreens() = checkSelectionRetry(rejected = false)

    private fun checkSelectionRetry(rejected: Boolean) = withIdeModel { model ->
        for ((width, wide) in listOf(360 to false, 960 to true)) {
            var live = !rejected
            val view = VibeMemory { live }
            val client = client()
            val project = VibeProject("p", "Test project")
            val first = VibeHostOverview(version = 1, connected = true, installed = true, project = project.id,
                projects = listOf(project), conversation = "first", messages = listOf(VibeMessage(body = "Previous message")))
            view.bind(client)
            view.accept(client.host.id, first)
            view.openProject(client.host.id, project.id, "wanted")
            view.submitSelection()
            if (!rejected) view.accept(view.host, first.copy(ack = "request-1"))
            assertFalse(view.canSubmit)
            val ide: @Composable () -> Unit = { view.Ide(model, {}, {}, {}) }
            inspectVibePanel(width, 640, content = ide) { nodes ->
                assertTrue(nodes.withText(t("preview.loading")).isEmpty(), "Still loading at width $width")
                assertEquals(wide, view.tabs.wide)
                assertTrue(nodes.withText("Previous message").isEmpty())
                val button = nodes.projectsBelow(t("vibe.stale"))
                assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
            }
            assertEquals(VibeScreen.Projects, view.popup)
            // A late reply while the chooser is open cannot complete the rejected selection.
            val reply = first.copy(conversation = "wanted", conversations = listOf(VibeConversation("wanted", "Wanted")),
                messages = listOf(VibeMessage(body = "Selected message")))
            view.accept(view.host, reply.copy(ack = "request-1"))
            assertFalse(view.canSubmit)
            assertNull(view.pending)
            assertEquals(if (rejected) 0 else 1, client.requests.size)
            live = true
            inspectVibePanel(width, 640, content = ide) { nodes ->
                assertTrue(nodes.vibeControl(project.name).config[SemanticsActions.OnClick].action!!.invoke())
            }
            assertNull(view.popup)
            assertEquals(project.id, view.pending.str("project"))
            assertEquals(JsonPrimitive(true), view.pending?.get("latest"))
            view.submitSelection()
            inspectVibePanel(width, 640, content = ide) { nodes ->
                assertEquals(1, nodes.withText(t("preview.loading")).size)
                assertTrue(nodes.withText(t("vibe.stale")).isEmpty())
                assertTrue(nodes.withText("Selected message").isEmpty())
            }
            view.accept(view.host, reply.copy(ack = if (rejected) "request-1" else "request-2"))
            assertTrue(view.canSubmit)
            inspectVibePanel(width, 640, content = ide) { nodes ->
                assertEquals(1, nodes.withText("Selected message").size)
                assertTrue(nodes.withText(t("preview.loading")).isEmpty())
            }
        }
    }

    @Test fun failedSelectionKeepsServerErrorAndPrioritizesConnectionGuidance() = withIdeModel { model ->
        val view = VibeMemory()
        val client = client()
        val ready = VibeHostOverview(connected = true, installed = true, project = "p")
        view.bind(client)
        view.accept(client.host.id, ready)
        view.openProject(client.host.id, "p", "wanted")
        view.submitSelection()
        val failed = ready.copy(error = "Server refused selection")
        for (state in listOf(failed, failed.copy(connected = false), failed.copy(installed = false))) {
            view.accept(view.host, state)
            inspectVibePanel(360, 640, content = { view.Ide(model, {}, {}, {}) }) { nodes ->
                val connected = state.connected && state.installed
                assertEquals(1, nodes.withText(failed.error).size)
                nodes.projectsBelow(t(if (connected) "vibe.stale" else "vibe.connect"))
                assertTrue(nodes.withText(t(if (connected) "vibe.connect" else "vibe.stale")).isEmpty())
                assertTrue(nodes.withText(t("preview.loading")).isEmpty())
            }
        }
    }

    @Test fun latePreviousChatCannotCompleteOrUndoASelection() {
        val view = splitChat()
        val first = view.overview
        view.openProject(view.host, "p", "next")
        val before = view.tabs.workspace
        view.submitSelection()
        val next = first.copy(conversation = "next", ack = "request-1")
        view.accept(view.host, next.copy(ack = "old"))
        assertTrue(view.loadingPage, "even the right ID needs its own receipt")
        view.accept(view.host, first.copy(ack = "old"))
        assertEquals(before, view.tabs.workspace)
        view.accept(view.host, next)
        assertFalse(view.loadingPage)
        view.tabs.resize(false, view)
        view.accept(view.host, first.copy(ack = "old"))
        assertTrue(view.loadingPage)
        view.tabs.resize(true, view)
        assertEquals(before, view.tabs.workspace)
        assertEquals("next", view.tabs.selected?.conversation)
        assertTrue(view.loadingPage)
        view.tabs.change(view) { it.select(assertNotNull(before.activeTab)) }
        assertEquals("next", view.pending.str("conversation"))
    }

    @Test fun projectShortcutResolvesWhileNarrowAndReusesTheExistingGroup() {
        for (chat in listOf("first", "next", "")) {
            val view = splitChat()
            val tabs = view.tabs
            val original = tabs.workspace.groups.values.flatMap { it.tabs }.single()
            val first = view.overview
            view.openProject(view.host, "p")
            val shortcut = assertNotNull(tabs.workspace.activeTab)
            view.submitSelection()
            tabs.resize(false, view)
            view.accept(view.host, first.copy(conversation = chat, ack = "request-1"))
            assertEquals(chat, tabs.selected?.conversation)
            tabs.resize(true, view)
            assertFalse(view.loadingPage)
            assertEquals(if (chat == "first") original else shortcut, tabs.workspace.activeTab)
            assertEquals(if (chat == "first") 1 else 2, tabs.workspace.groups.values.sumOf { it.tabs.size })
        }
    }

    @Test fun projectShortcutRequiresItsOwnHostAndProjectAcrossResizes() {
        val view = splitChat()
        val tabs = view.tabs
        val first = view.overview
        view.openProject(view.host, "p")
        val shortcut = assertNotNull(tabs.selected)
        val before = tabs.workspace
        tabs.resize(false, view)
        view.submitSelection()
        view.accept("elsewhere", first.copy(ack = "request-1"))
        tabs.resize(true, view)
        assertEquals(before, tabs.workspace)
        assertEquals(shortcut, tabs.selected)
        view.accept(view.host, first.copy(ack = "request-1", project = "other"))
        view.accept(view.host, first.copy(ack = "request-1"))
        assertTrue(view.loadingPage)
        assertEquals(shortcut, tabs.selected)
        tabs.change(view) { it.select(assertNotNull(before.activeTab)) }
        assertEquals(shortcut.selection(), view.pending)
        view.submitSelection()
        view.accept(view.host, first.copy(ack = "request-2"))
        assertFalse(view.loadingPage)
        assertEquals(1, tabs.workspace.groups.values.sumOf { it.tabs.size })
    }

    @Test fun confirmedDeletionCanReturnToTheOpenNewChat() {
        val view = splitChat("")
        val tabs = view.tabs
        val newChat = tabs.workspace.groups.values.flatMap { it.tabs }.single()
        val empty = view.overview
        view.openProject(view.host, "p", "existing")
        view.submitSelection()
        view.accept(view.host, empty.copy(conversation = "existing", ack = "request-1"))
        assertTrue(view.canSubmit)
        val receipt = assertNotNull(view.submit(command("delete", "confirmed" to true)))
        view.accept(view.host, empty.copy(ack = receipt))
        assertEquals(newChat, tabs.workspace.activeTab)
        assertEquals("", tabs.selected?.conversation)
        assertEquals(1, tabs.workspace.groups.values.sumOf { it.tabs.size })
        assertFalse(view.loadingPage)
    }

    @Test fun hiddenSplitSnapshotsKeepChatMetadataUntilTheLastTabCloses() {
        val view = VibeMemory()
        val tabs = view.tabs
        view.host = "lab"
        val chat = VibeConversation("a", "First chat", profile = buildJsonObject { put("model", "first-model") })
        val first = VibeHostOverview(connected = true, installed = true, project = "one", conversation = chat.id,
            conversations = listOf(chat, VibeConversation("other")), seq = 7, ack = "private receipt",
            messages = listOf(VibeMessage(seq = 7, body = "first")), tasks = listOf(VibeTask(id = "work")))
        view.accept(view.host, first)
        view.go(VibeScreen.Chat)
        tabs.resize(true, view)
        val page = assertNotNull(tabs.selected)
        val chatId = assertNotNull(tabs.workspace.activeTab)
        view.go(VibeScreen.Tasks)
        val tasksId = assertNotNull(tabs.workspace.activeTab)
        tabs.change(view) { it.split(it.activeGroup, SplitAxis.Horizontal, 1000f, 600f, newId = "right") }
        // The first group is hidden before the next foreground snapshot arrives.
        tabs.showing(emptySet())
        view.openProject("lab", "two", "a")
        view.pending = null
        val other = first.copy(project = "two", conversations = listOf(chat.copy(name = "Other chat",
            profile = buildJsonObject { put("model", "other-model") })), messages = emptyList())
        view.accept(view.host, other)
        val cached = assertNotNull(tabs.snapshot(page, other))
        assertEquals(first.messages, cached.messages)
        assertEquals(first.tasks, cached.tasks)
        assertEquals(listOf(chat), cached.conversations)
        assertEquals("", cached.ack)
        assertEquals("other-model", view.composerProfile)
        assertEquals("first-model", view.previewProfile(page))
        tabs.showing(tabs.workspace.groups.keys)
        val update = VibeHostOverview(version = 42, project = "one", conversation = "a", seq = 8,
            messages = listOf(VibeMessage(seq = 8, body = "updated")))
        tabs.remember(view.host, update, preview = true)
        tabs.remember(view.host, first, preview = true)
        tabs.remember("elsewhere", update.copy(seq = 9, messages = emptyList()), preview = true)
        tabs.showing(emptySet())
        tabs.resize(false, view)
        assertTrue(tabs.background.isEmpty())
        tabs.resize(true, view)
        tabs.showing(tabs.workspace.groups.keys)
        assertEquals(update.messages, tabs.snapshot(page, first, summary = true)?.messages)
        assertEquals(42L, tabs.snapshot(page)?.version)
        assertEquals(chat, view.previewChat(page))
        assertEquals("first-model", view.previewProfile(page))
        tabs.change(view) { it.close(chatId) }
        assertEquals(update.messages, tabs.snapshot(assertNotNull(tabs.page(tasksId)))?.messages)
        tabs.change(view) { it.close(tasksId) }
        tabs.remember(view.host, update, preview = true)
        assertNull(tabs.snapshot(page))
    }

    @Test fun newChatPreviewKeepsLocalChoicesSeparateFromProjectShortcutsAndFirstSend() {
        val view = VibeMemory()
        val tabs = view.tabs
        view.host = "host"
        view.bind(client(view.host))
        val project = VibeProject("p", settings = Json.parseToJsonElement("""{"main":{"model":"default"}}"""))
        val initial = VibeHostOverview(connected = true, installed = true, project = "p", projects = listOf(project))
        view.accept(view.host, initial)
        view.go(VibeScreen.Chat)
        tabs.resize(true, view)
        val page = assertNotNull(tabs.selected)
        val id = assertNotNull(tabs.workspace.activeTab)
        assertEquals("default", view.previewProfile(page))
        view.picker = "chat"
        view.chooseProfile(buildJsonObject { put("model", "custom") })
        view.editDraft(view.key, TextFieldValue("unsent"))
        tabs.change(view) { it.split(it.activeGroup, SplitAxis.Horizontal, 1000f, 600f) }
        view.openProject("host", "p")
        val shortcut = assertNotNull(tabs.selected)
        assertNull(shortcut.conversation)
        assertNull(tabs.snapshot(shortcut, initial))
        assertEquals("", view.previewProfile(shortcut))
        assertNull(view.drafts[shortcut.key])
        view.submitSelection()
        view.accept(view.host, initial.copy(conversation = "existing", ack = "request-1"))
        assertEquals("default", view.composerProfile)
        assertEquals("custom", view.previewProfile(page))
        assertEquals("unsent", view.drafts[page.key]?.text)
        assertNotNull(tabs.snapshot(page))
        tabs.sent(page.key, "created")
        assertNull(tabs.snapshot(page))
        assertEquals("created", tabs.page(id)?.conversation)
        assertEquals("existing", tabs.selected?.conversation)
    }

    @Test fun splitPagesReuseTheRightGroupAndFollowFirstSendReceipts() {
        val view = VibeMemory()
        val tabs = view.tabs
        view.host = "host"
        val draft = VibeHostOverview(connected = true, installed = true, project = "p")
        view.accept(view.host, draft)
        view.go(VibeScreen.Chat)
        tabs.resize(true, view)
        val chat = assertNotNull(tabs.workspace.activeTab)
        val top = tabs.workspace.activeGroup
        view.go(VibeScreen.Tasks)
        val tasks = assertNotNull(tabs.workspace.activeTab)
        tabs.change(view) { it.drop(chat, WorkspaceDrop(top, DropEdge.Bottom), 640f, 800f) }
        assertEquals(VibeScreen.Chat, view.screen)
        val bottom = tabs.workspace.activeGroup
        view.pendingDrafts[view.host] = PendingDraft("sent", view.key, "hello")
        view.go(VibeScreen.Tasks)
        assertEquals(top, tabs.workspace.activeGroup)
        view.accept(view.host, draft.copy(conversation = "created", ack = "sent"))
        assertEquals("created", tabs.page(chat)?.conversation)
        assertEquals("created", tabs.page(tasks)?.conversation)
        view.go(VibeScreen.Chat)
        assertEquals(bottom, tabs.workspace.activeGroup)
        assertEquals(chat, tabs.workspace.activeTab)
        assertEquals(2, tabs.workspace.groups.values.sumOf { it.tabs.size })
        tabs.change(view) { it.close(chat) }
        assertNull(tabs.selected)
        tabs.change(view) { it.merge(top) }
        assertEquals(tasks, tabs.workspace.activeTab)
        assertEquals(VibeScreen.Tasks, view.screen)
    }

    @Test fun handoffDecisionsBelongToTheUserEvenWithAnAgentOnTheTask() {
        for (role in listOf("user", "note", "aside", "answer", "approved", "declined")) {
            val message = vibeJson.decodeFromString<VibeMessage>("""{"role":"$role","agent":"Codex"}""")
            assertTrue(message.isUserAction)
            assertFalse(message.copy(role = "approved", state = "timeout").isUserAction)
            assertEquals("Codex", message.agent)
            assertFalse(message.copy(role = "assistant").isUserAction)
        }
    }

    @Test fun chatProgressMovesContinuouslyAcrossUpdatesAndWraps() {
        val view = VibeMemory()
        val scheme = lightColorScheme(primary = Color.Black)
        val progress = mutableStateOf(VibeProgress("vibe.sending", animated = true))
        val height = mutableStateOf(360.dp)
        driveVibePanel(160, 48, content = {
            MaterialTheme(colorScheme = scheme) { view.ChatProgress(progress.value, height.value) }
        }) {
            // Sample both layouts in 40 columns. Each render advances 32 ms (one column).
            var first = 0
            repeat(90) { frame ->
                if (frame == 8) progress.value = VibeProgress("vibe.working", agents = "Codex", animated = true)
                val fullWidth = frame in 50..84
                height.value = if (fullWidth) 64.dp else 360.dp
                render()
                val pixels = image.toPixelMap()
                val lit = (0 until 40).filter { x ->
                    val color = if (fullWidth) pixels[4 * x + 2, 2] else pixels[VibeInset.value.toInt() + x, 24]
                    color.red < 0.5f
                }
                assertTrue(lit.size in 13..15, "frame $frame: $lit")
                val start = lit.single { (it + 39) % 40 !in lit }
                if (frame == 0) first = start
                // Allow one column for antialiasing at the rounded ends.
                val expected = (first + frame) % 40
                assertTrue(start in setOf((expected + 39) % 40, expected, (expected + 1) % 40), "frame $frame: $lit")
            }
        }
    }

    @Test fun chatProgressFollowsReceiptsAndStopsOnDisconnect() {
        val view = VibeMemory()
        view.host = "lab"
        val draft = VibeHostOverview(project = "p", connected = true, installed = true)
        assertNull(draft.runTiming)
        assertNull(draft.accepting(command("file")).progress)
        val sending = draft.accepting(command("send"))
        assertEquals(VibeProgress("vibe.sending", animated = true), sending.progress)
        view.accept(view.host, sending)
        val live = vibeJson.decodeFromString<VibeHostOverview>("""{
            "project":"p","conversation":"new","status":"running","connected":true,"installed":true,"run":"r",
            "timing":{"run":"r","userSeq":3,"summary":{"text":"max 2","sinceMs":10500}},
            "progress":{"phase":"vibe.working","agents":"Codex","detail":"Read file","started":10.5,"animated":true},
            "messages":[{"seq":1,"role":"tool","agent":"Agy","model":"Gemini Pro","state":"running","body":"Read file"},
                        {"seq":2,"role":"tool","agent":"Codex","state":"declined","body":"Read file"},{"seq":3,"role":"user"}]
        }""")
        assertEquals(listOf("AGY · Gemini Pro", "Codex", ""), live.messages.map { it.author })
        assertEquals(listOf("running", "declined", ""), live.messages.map { it.toolState(true) })
        assertEquals(listOf("", "declined", ""), live.messages.map { it.toolState(false) })
        assertNull(statusStyle(""))
        for (state in listOf("running", "waiting", "done", "failed", "stopped", "declined")) assertNotNull(statusStyle(state))
        view.accept(view.host, live)
        val activity = assertNotNull(view.overview.progress)
        assertEquals("vibe.working", activity.phase)
        assertEquals("Codex", activity.agents)
        assertEquals("Read file", activity.detail)
        assertTrue(activity.animated)
        val start = assertNotNull(activity.started)
        assertNull(elapsedTurn(start, 9000))
        assertEquals("00:00", elapsedTurn(start, 10500))
        assertEquals("01:03", elapsedTurn(start, 74000))
        assertEquals("↓ 01:04", remainingDecision(74.0, 10500))
        assertEquals("↓ 00:00", remainingDecision(74.0, 74001))
        val timer = assertNotNull(view.overview.runTiming).summary
        assertEquals("max 2  01:03", timer.display(74000))
        assertEquals(listOf(timer), live.logTiming(VibeEvent(seq = 3, kind = "user")))
        assertTrue(live.logTiming(VibeEvent(seq = 1, kind = "user")).isEmpty())
        assertNull(live.copy(run = "next").runTiming)
        assertNull(live.copy(connected = false).runTiming)
        assertEquals(activity, live.accepting(command("older")).progress)
        assertEquals("vibe.stopping", live.accepting(command("stop")).progress?.phase)
        assertEquals(activity, live.accepting(command("send")).progress, "Another message does not hide the work")
        view.unbind(view.host)
        assertNull(view.overview.progress)
        assertNull(view.overview.timing)
        view.accept(view.host, draft)
        assertNull(view.overview.progress)
    }

    @Test fun messagesDuringARequestNameTheirChatAndSideQuestionsStayApart() {
        val client = client()
        val view = VibeMemory()
        view.host = "lab"
        view.bind(client)
        val state = VibeHostOverview(version = 3, connected = true, installed = true, project = "p", conversation = "c",
            conversations = listOf(VibeConversation("c", profile = buildJsonObject { put("model", "test") })))
        view.go(VibeScreen.Chat)
        fun send(text: String, now: VibeHostOverview): JsonObject? {
            view.accept(view.host, now)
            view.pending = null
            view.editDraft(view.key, TextFieldValue(text))
            val count = client.requests.size
            view.send()
            if (client.requests.size == count) {
                assertEquals(text, view.drafts[view.key]?.text)
                return null
            }
            view.accept(view.host, now.copy(ack = "request-${count + 1}"))
            assertNull(view.drafts[view.key])
            return vibeJson.parseToJsonElement(client.requests.last()) as JsonObject
        }
        for (status in listOf("running", "waiting")) {
            val sent = assertNotNull(send("use tabs", state.copy(status = status)))
            assertEquals(listOf("p", "c", ""), listOf("project", "conversation", "plan").map(sent::str))
        }
        assertNull(send("too late", state.copy(status = "stopping")))
        assertNull(send("/btw ", state.copy(status = "running")))
        // The switch waits for a request it can apply to and stays off after that.
        view.planning = true
        assertEquals("", assertNotNull(send("/btw why?", state)).str("plan"))
        assertEquals("", assertNotNull(send("use tabs", state.copy(status = "running"))).str("plan"))
        assertTrue(view.planning)
        val planned = assertNotNull(send("rename it", state))
        assertEquals(listOf("", "", "true"), listOf("project", "conversation", "plan").map(planned::str))
        assertFalse(view.planning)
        assertEquals("", assertNotNull(send("and this", state)).str("plan"))
        // A rejected request keeps the choice with its draft.
        view.planning = true
        view.accept(view.host, state)
        view.editDraft(view.key, TextFieldValue("again"))
        view.send()
        view.accept(view.host, state.copy(error = "rejected"))
        assertTrue(view.planning)
        // A new chat has nobody to ask yet.
        val new = state.copy(conversation = "", projects = listOf(VibeProject("p",
            settings = vibeJson.parseToJsonElement("{\"main\":{\"model\":\"test\"}}"))))
        assertNull(send("/btw hello?", new))
        assertEquals(t("vibe.aside_first"), view.warning)
        assertEquals(listOf(null, null, "", "why?"), listOf("btw", "/btwx", " /btw", "/btw\n why? ").map(::asideQuestion))

        val live = vibeJson.decodeFromString<VibeHostOverview>("""{"messages":[
            {"role":"note","state":"queued"},{"role":"note","state":"sending"},{"role":"note","state":"sent"},
            {"role":"note","state":"unsent"},{"role":"note","state":"unsure"},{"role":"aside","state":"running"},
            {"role":"aside","state":"done"},{"role":"reply","state":"failed","exchange":{"question":"why?"}},{"role":"user"}
        ]}""").messages
        val fixed = listOf("vibe.note_sent", "vibe.note_unsent", "vibe.note_unsure")
        assertEquals(listOf("vibe.note_queued", "vibe.note_queued") + fixed + listOf("vibe.aside_running", "", "", ""),
            live.map { it.delivery(true) })
        assertEquals(listOf("", "") + fixed + listOf("", "", "", ""), live.map { it.delivery(false) })
        assertEquals(listOf("aside", "aside", "reply"), live.filter { it.isAside }.map { it.role })
        assertEquals("why?", live[7].exchange?.question)
    }

    @Test fun questionCardsSubmitOnlyTheCurrentSelectionOrCustomAnswer() {
        for (multiple in listOf(false, true)) {
            val client = client()
            val view = VibeMemory()
            view.host = client.host.id
            view.bind(client)
            view.go(VibeScreen.Chat)
            val ticket = vibeJson.decodeFromString<VibeApproval>("""{"id":"qa","kind":"question","revision":7,"body":"Parts",
                "form":{"question":"Parts","options":[{"label":"UI","recommended":true},{"label":"Core","description":"Rust"}],
                    "multiple":$multiple,"custom":true,"index":1,"total":2}}""")
            val state = sendable.copy(version = 1, status = "running", approvals = listOf(ticket))
            view.accept(view.host, state)
            view.pending = null
            driveVibePanel(320, 640, content = { view.ApprovalRequest(ticket) }) {
                fun press(label: String) {
                    val node = nodes().vibeControl(label)
                    assertTrue(node.boundsInRoot.height >= 48)
                    assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
                    render()
                }
                assertTrue(nodes().vibeControl(t("vibe.question_next")).config.contains(SemanticsProperties.Disabled))
                press("UI")
                press("Core")
                assertTrue(client.requests.isEmpty())
                press(t("vibe.question_next"))
            }
            val request = vibeJson.parseToJsonElement(client.requests.single()).jsonObject
            assertEquals("qa", request.str("approval"))
            assertEquals("7", request.str("revision"))
            assertEquals(if (multiple) "[0,1]" else "[1]", request["answer"].getField("selected").toString())
            view.accept(view.host, state.copy(version = 2, approvals = emptyList()))
            assertTrue(view.choices.isEmpty())
            view.accept(view.host, state.copy(version = 3))
            fun typeAnswer() {
                inspectVibePanel(360, 640, content = { view.ApprovalRequest(ticket) }) { nodes ->
                    assertTrue(nodes.vibeControl(t("vibe.question_custom")).config[SemanticsActions.OnClick].action!!.invoke())
                }
            }
            typeAnswer()
            view.accept(view.host, state.copy(version = 4, approvals = listOf(ticket.copy(revision = 8))))
            assertNull(view.prompt)
            assertEquals(1, client.requests.size)
            view.accept(view.host, state.copy(version = 5))
            typeAnswer()
            assertNotNull(view.prompt).confirm("직접 입력")
            assertEquals("직접 입력", vibeJson.parseToJsonElement(client.requests.last()).str("text"))
        }
    }

    @Test fun planCardStartsTheWorkAndSideAnswersRepeatTheirQuestion() {
        val client = client()
        val view = VibeMemory()
        view.host = "lab"
        view.bind(client)
        view.go(VibeScreen.Chat)
        val state = VibeHostOverview(version = 1, connected = true, installed = true, project = "p", conversation = "c",
            status = "waiting", run = "run", approvals = listOf(VibeApproval("a", "t", "proposal", "Start?", 4)),
            messages = listOf(VibeMessage(1, "note", "Keep manual mode", state = "sent"),
                VibeMessage(2, "reply", "In retry()", agent = "Codex", exchange = VibeExchange(question = "Which file?"))))
        view.accept(view.host, state)
        view.pending = null
        inspectVibePanel(420, 900, content = { view.Conversation(false) {} }) { nodes ->
            val labels = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            for (label in listOf("/btw", "Which file?", t("vibe.note_sent"))) assertContains(labels, label)
            for (label in listOf("vibe.decline", "vibe.revise", "vibe.stop", "vibe.send")) nodes.vibeControl(t(label))
            assertTrue(nodes.vibeControl(t("vibe.start_work")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertEquals(command("decide", "approval" to "a", "revision" to 4L, "answer" to true).toString(), client.requests.single())
    }

    @Test fun failedProviderKeepsRecoveryTextAndPinsRestartToTheVisibleRun() {
        val state = vibeJson.decodeFromString<VibeHostOverview>("""{
            "connected":true,"installed":true,"project":"p","conversation":"c","status":"failed","run":"first",
            "messages":[{"seq":9,"role":"failed","agent":"Grok","body":"Check the CLI."}],
            "tasks":[{"id":"job","status":"failed","error":"Check the CLI."}]
        }""")
        val view = VibeMemory()
        view.host = "lab"
        view.accept(view.host, state)
        val failure = view.overview.messages.single()
        assertEquals("failed", failure.role)
        assertEquals(view.overview.tasks.single().error, failure.body)
        val restart = assertNotNull(view.overview.restartRequest())
        assertEquals(command("restart", "run" to "first"), restart)
        for (unavailable in listOf(state.copy(connected = false), state.copy(busy = true), state.copy(run = ""),
            state.copy(status = "running"), state.copy(status = "done"))) {
            view.accept(view.host, unavailable)
            assertNull(view.overview.restartRequest())
            assertNull(view.pending)
        }
        view.accept(view.host, state.copy(status = "stopped", run = "second"))
        assertEquals("second", view.overview.restartRequest().str("run"))
        assertEquals("first", restart.str("run"))
    }

    @Test fun chatAndTaskResultsDecodeTheSameNativeBlocks() {
        val raw = checkNotNull(javaClass.getResourceAsStream("/vibe-message.json")).bufferedReader().use { it.readText() }
        val message = vibeJson.decodeFromString<VibeMessage>(raw)
        val job = vibeJson.decodeFromJsonElement<VibeTask>(JsonObject(
            vibeJson.parseToJsonElement(raw).jsonObject + ("result" to JsonPrimitive(message.body))))
        assertEquals(message.body, job.result)
        assertEquals(message.blocks, job.blocks)
        assertEquals(listOf("src/test.rs"), job.links)
        val text = assertIs<VibeBlock.Text>(message.blocks.first())
        val styled = styledSpans(text.spans, androidx.compose.material3.lightColorScheme())
        assertEquals("• 한글 and 日本語 open", styled.text)
        assertTrue(styled.spanStyles.any { it.item.fontWeight == androidx.compose.ui.text.font.FontWeight.SemiBold &&
            styled.text.substring(it.start, it.end) == "한글" })
        assertTrue(styled.spanStyles.any { it.item.fontStyle == androidx.compose.ui.text.font.FontStyle.Italic &&
            styled.text.substring(it.start, it.end) == "日本語" })
        val table = assertIs<VibeBlock.Table>(job.blocks[1])
        assertTrue(table.rows.all { it.size == table.columns.size })
        assertEquals(listOf("Left", "Center", "Right"), table.columns.map { it.alignment.toString() })
        assertTrue(table.columns.sumOf { it.cellWidth.value.toInt() } > 390)
        val code = assertIs<VibeBlock.Code>(message.blocks.last())
        assertEquals("rust", code.language)
        assertEquals("let x = \"[skip](ignore.rs)\";\n", code.text)
        assertEquals(message.links, job.links)
    }

    @Test fun chatFoldsOlderToolsAcrossPagesButKeepsExchangesAndSearchResults() {
        val view = VibeMemory()
        view.host = "lab"
        val tools = (1L..1500L).map { VibeMessage(it, "tool", "read $it") }
        val chat = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c", messages = tools)
        view.accept(view.host, chat)
        fun rows(messages: List<VibeMessage>) = vibeChatRows(messages, "", view.unfoldedTools, view.expandedTools)
        val run = rows(tools.drop(500)).first() as VibeChatRow.Tools
        assertEquals(1000, run.count)
        assertEquals(listOf(1496L, 1497L, 1498L, 1499L, 1500L), rows(tools).drop(1).map { it.id })
        assertEquals(5, rows(tools.take(5)).size)
        view.toggleGroup(run)
        val paged = rows(tools)
        assertEquals(1501, paged.size)
        assertEquals(run.id, paged.first().id)
        view.toggleTool(510)
        view.accept(view.host, chat.copy(conversation = "other"))
        assertEquals(6, rows(tools).size)
        view.accept(view.host, chat)
        view.toggleGroup(paged.first() as VibeChatRow.Tools)
        assertFalse(view.toolExpanded(510))
        view.toggleTool(1495)
        assertEquals(1495L, rows(tools)[1].id)
        val user = VibeMessage(0, "user", "request")
        val exchange = VibeMessage(8, "agent", "handoff", exchange = VibeExchange(peer = "B"))
        val history = listOf(user) + tools.take(7) + exchange + tools.drop(8).take(7)
        val grouped = rows(history)
        assertEquals(listOf(0L, "tools:1", 3L, 4L, 5L, 6L, 7L, 8L, "tools:9", 11L, 12L, 13L, 14L, 15L),
            grouped.map { it.id })
        assertEquals(14, vibeChatRows(history, "READ").size)
    }

    @Test fun toolGroupButtonRevealsEarlierOutputAndOnlyKnownEffort() {
        val view = VibeMemory()
        view.host = "lab"
        val profile = buildJsonObject { put("agent", "Codex"); put("model", "gpt"); put("effort", "high") }
        val task = VibeTask(id = "t", profile = profile)
        val sample = VibeMessage(role = "tool", agent = "Codex", model = "gpt", task = "t")
        val author = "${sample.author} · high"
        assertEquals(author, sample.toolAuthor(listOf(task)))
        assertEquals(author, sample.toolAuthor(listOf(task.copy(origin = profile, profile = JsonNull))))
        val different = JsonObject(profile + ("effort" to JsonPrimitive("low")))
        assertEquals(sample.author, sample.toolAuthor(listOf(task.copy(origin = different))))
        assertEquals(sample.author, sample.toolAuthor(listOf(task.copy(id = "another"))))
        assertEquals(sample.author, sample.toolAuthor(listOf(task.copy(profile = JsonObject(profile - "effort")))))
        val chat = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
            messages = (1L..7L).map { sample.copy(seq = it, body = "read $it", state = if (it == 1L) "failed" else "done") },
            tasks = listOf(task))
        view.accept(view.host, chat)
        view.go(VibeScreen.Chat)
        val content: @Composable () -> Unit = { view.Conversation(false, false, {}) {} }
        val title = tr("vibe.tools_used", 7)
        inspectVibePanel(360, 740, content = content) { nodes ->
            assertTrue(nodes.described("read 1").isEmpty())
            assertEquals(5, nodes.described(author).size)
            assertTrue(nodes.withText("${t("vibe.failed")} 1").isNotEmpty())
            assertTrue(nodes.vibeControl(title).config[SemanticsActions.OnClick].action!!.invoke())
        }
        inspectVibePanel(360, 740, content = content) { nodes ->
            assertEquals(7, nodes.described(author).size)
            assertTrue(nodes.described("read 1").isNotEmpty())
            assertTrue(nodes.vibeControl(title).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertTrue(view.unfoldedTools.isEmpty())
    }

    @Test fun historyUpdatesKeepTheReaderDraftAndExpandedToolsScoped() {
        val view = VibeMemory()
        val path = "src/" + "日本語-한글-😀/".repeat(60) + "test.rs"
        val profile = buildJsonObject { put("model", "long-model".repeat(100)) }
        val history = (1L..1500L).map { VibeMessage(seq = it, role = "tool", body = "行 $it\n$path") }
        val chat = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "chat",
            conversations = listOf(VibeConversation(id = "chat", profile = profile)), messages = history)
        view.host = "lab"
        view.accept(view.host, chat)
        view.go(VibeScreen.Chat)
        val draft = TextFieldValue("이어 쓰기", TextRange(1, 3), TextRange(0, 2))
        view.editDraft(view.key, draft)
        val list = androidx.compose.foundation.lazy.LazyListState(400, 13)
        view.lists[view.key] = list
        view.toggleTool(401)
        for (body in listOf("**未完", "[link]($path", "```txt\n[x](none.rs)")) {
            val live = VibeMessage(streaming = true, role = "assistant", body = body)
            view.accept(view.host, chat.copy(messages = history + live,
                approvals = listOf(VibeApproval(id = "wait", kind = "permission"))))
            assertTrue(view.toolExpanded(401))
            assertEquals(draft, view.drafts[view.key])
            assertSame(list, view.lists[view.key])
            assertEquals(400, list.firstVisibleItemIndex)
            assertEquals(13, list.firstVisibleItemScrollOffset)
            assertEquals("long-model".repeat(100), view.composerProfile)
            assertEquals(body, view.overview.messages.last().body)
            assertTrue(view.overview.messages.last().links.isEmpty())
        }
        view.accept(view.host, chat.copy(conversation = "other"))
        assertFalse(view.toolExpanded(401))
        assertNull(view.lists[view.key])
        view.accept(view.host, chat)
        assertTrue(view.toolExpanded(401))
        view.toggleTool(401)
        assertFalse(view.toolExpanded(401))
    }

    @Test fun taskGraphSeparatesLongArrowsAndReusesClearLanes() {
        fun job(id: String, stage: Int, vararg depends: String) = VibeTask(
            id = id, kind = "work", round = 1, stage = stage, spec = VibePlan(id = id, depends = depends.toList()))
        val jobs = listOf(
            job("a", 0), job("b", 0), job("c", 0), job("d", 1, "b"),
            job("e", 2, "a", "b", "c", "d"), job("f", 3, "a", "c", "e"), job("g", 4, "e", "f"))
        val graph = taskGraph(jobs, 1)
        fun lane(from: String, to: String) = graph.edges.single { it.from.job.id == from && it.to.job.id == to }.lane
        assertNull(lane("d", "e"))
        val shortcuts = graph.edges.mapNotNull { it.lane }
        val join = listOf("a", "b", "c").map { assertNotNull(lane(it, "e")) }
        assertTrue(join.first().port < 0 && join.last().port > 0)
        assertEquals(4, (join.map { it.port } + 0).distinct().size)
        assertEquals(5, shortcuts.map { it.y }.distinct().size)
        assertEquals(lane("a", "e"), lane("e", "g"))
        assertTrue(graph.height <= graph.viewport)
        assertTrue(shortcuts.all { graph.top + it.y in 1 until graph.height })

        val view = VibeMemory()
        view.host = "lab"
        view.accept("lab", VibeHostOverview(connected = true, installed = true, project = "p",
            conversation = "c", run = "r", tasks = jobs))
        view.go(VibeScreen.Tasks)
        assertTrue(view.selectTask("e") { "ok" })
        inspectVibePanel(900, 520, content = { view.TaskList() }) { nodes ->
            val cards = nodes.filter { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription)?.any { it.startsWith(t("vibe.graph")) } == true
            }
            assertEquals(jobs.size, cards.size)
            val top = cards.minOf { it.boundsInRoot.top }
            val bottom = cards.maxOf { it.boundsInRoot.bottom }
            assertTrue(shortcuts.all { top + it.y < top || top + it.y > bottom })
        }
    }

    @Test fun taskGraphMapsPlanNamesWithinOneRoundAndFiltersByJobId() {
        val view = VibeMemory()
        val host = vibeJson.decodeFromString<VibeHostOverview>("""{
            "connected":true, "installed":true, "project":"p", "conversation":"c", "run":"r",
            "timing":{"run":"r","summary":{"text":"max 3  ·  12.34 s"},
              "steps":[{"text":"prompt  2.34 s"}],
              "tasks":{"a":[{"text":"Git worktree  ✓"},{"text":"⏳  —"}]}},
            "tasks":[
              {"id":"old","kind":"work","round":1,"status":"stopped","skipped":"Parents · blocked","spec":{"id":"a"}},
              {"id":"a","kind":"work","round":2,"stage":2,"wait":"depends","profile":{"agent":"Claude","model":"sonnet"},
               "spec":{"id":"join","role":"reviewer","depends":["b","c"],"paths":["tests"],"done":"All tests pass"}},
              {"id":"b","kind":"work","round":2,"spec":{"id":"a"}},
              {"id":"c","kind":"work","round":2,"stage":1,"spec":{"id":"b","depends":["a"]}},
              {"id":"d","kind":"work","round":2,"stage":1,"spec":{"id":"c","depends":["a"]}},
              {"id":"review","kind":"review","round":2}
            ],
            "events":[{"seq":7,"task":"a","body":"tests"},{"seq":8,"task":"old","body":"old job"}]
        }""")
        val graph = taskGraph(host.tasks, 2)
        assertEquals(listOf("b","c","d","a"), graph.nodes.map { it.job.id })
        assertEquals(listOf("b" to "c","b" to "d","c" to "a","d" to "a"),
            graph.edges.map { (start,end) -> start.job.id to end.job.id })
        assertTrue(graph.edges.all { (from,to) -> from.x < to.x })
        assertEquals(graph.nodes[0].y, graph.nodes[3].y)
        assertNotEquals(graph.nodes[1].y, graph.nodes[2].y)
        view.host = "lab"
        view.accept("lab", host)
        view.go(VibeScreen.Tasks)
        view.logState.detail = "lab:8"
        val requests = mutableListOf<JsonObject>()
        fun choose(id: String) = view.selectTask(id) { requests.add(it); "ok" }
        assertTrue(choose(graph.nodes.last().job.id))
        assertEquals(command("task","task" to "a"), requests.single())
        val selected = assertNotNull(view.selectedTask)
        assertEquals("join", selected.spec.id)
        assertTrue(selected.details(".").contains("All tests pass"))
        assertEquals("depends", selected.wait)
        val timing = assertNotNull(host.runTiming)
        assertEquals("max 3  ·  12.34 s", timing.summary.display(Long.MAX_VALUE))
        assertEquals("Parents · blocked", host.tasks.first().skipped)
        assertTrue(selected.skipped.isEmpty())
        driveVibePanel(360, 960, content = { view.TaskList() }) {
            assertTrue(nodes().withText("prompt  2.34 s").isEmpty())
            assertEquals(1, nodes().withText("↷ Parents · blocked").size)
            val header = nodes().vibeControl("▸ " + timing.summary.text)
            assertTrue(header.config[SemanticsActions.OnClick].action!!.invoke())
            render()
            assertEquals(1, nodes().withText("prompt  2.34 s").size)
            assertEquals(1, nodes().withText("Git worktree  ✓").size)
            assertEquals(1, nodes().withText("⏳  —").size)
        }
        assertEquals(1, requests.size, "Expanding timings must not send another request")
        assertTrue(host.logTiming(host.events.last()).isEmpty())
        assertEquals("reviewer  ·  Claude · sonnet", host.logTiming(host.events.first()).first().text)
        view.logState.detail = "lab:7"
        inspectVibePanel(390, 720, content = { view.LogView() }) { nodes ->
            assertEquals(1, nodes.withText("Git worktree  ✓").size)
            assertEquals(1, nodes.withText("tests").size)
        }
        view.logState.detail = null
        assertNull(view.logState.detail)
        assertEquals(listOf(7L), host.events.filter { view.logState.filter.matches(HomeLogRow("lab","",it),0) }.map { it.seq })
        assertFalse(view.logState.filter.matches(HomeLogRow("other","",host.events.first()),0))
        assertFalse(choose("join"))
        assertFalse(view.selectTask("c") { null })
        assertEquals("a", view.task)
        assertTrue(choose(host.tasks[3].id))
        assertEquals("lab:c", view.logState.filter.task)
        view.accept("lab", host.copy(conversation="other", tasks=emptyList()))
        assertEquals("", view.task)
        view.accept("lab", host)
        assertEquals("c", view.task)
        assertEquals("lab:c", view.logState.filter.task)
        view.accept("lab", host.copy(run="replacement", tasks=listOf(host.tasks[3].copy(id="new"))))
        assertEquals("", view.task)
        assertEquals("", view.logState.filter.task)
    }

    @Test fun taskModelPickerPinsTheApprovalAndRevisionWhileOpen() {
        val view = VibeMemory()
        val task = VibeTask(id="work", kind="work", status="proposed", spec=VibePlan(id="b"))
        val approval = VibeApproval(id="ticket", kind="limit", revision=3)
        val state = VibeHostOverview(project="p", conversation="c", status="waiting",
            tasks=listOf(task), approvals=listOf(VibeApproval(kind="permission"), approval))
        view.host = "lab"
        view.accept("lab", state)
        view.go(VibeScreen.Tasks)
        assertTrue(view.selectTask(task.id) { "ok" })
        view.pickTaskModel()
        val model = buildJsonObject { put("agent","Codex"); put("model","test"); put("effort","low") }
        assertEquals(command("model","picker" to "task:work","profile" to model,"approval" to "ticket","revision" to 3),
            view.modelRequest(model))
        view.accept("lab", state.copy(approvals=listOf(approval.copy(id="replacement"))))
        assertNull(view.modelRequest(model))
        view.accept("lab", state.copy(approvals=listOf(approval.copy(revision=4)),tasks=listOf(task.copy(profile=model))))
        assertNull(view.modelRequest(model))
        view.back()
        assertEquals("work", view.task)
        assertEquals(model, view.selectedTask?.profile)
        view.pickTaskModel()
        assertEquals("4",view.modelRequest(model).str("revision"))
        view.accept("lab", state.copy(status="running", approvals=emptyList()))
        assertNull(view.modelRequest(model))
    }

    @Test fun draftEnterSelectsReferencesBeforeSendingAndShiftInsertsOneNewline() {
        val view = VibeMemory()
        view.host = "lab"
        view.accept(view.host, VibeHostOverview(connected = true, installed = true, project = "p",
            references = VibeReferences(id = "files", paths = listOf("src/a", "docs/b", "src/c"))))
        view.go(VibeScreen.Chat)
        val key = view.key
        val typed = TextFieldValue("use @src", TextRange(8))
        for (enabled in listOf(false, true)) {
            for (pressed in listOf(Key.Enter, Key.NumPadEnter, null)) {
                view.editDraft(key, typed)
                view.reference = assertNotNull(view.reference).copy(id = "files", index = 1)
                if (pressed == null) view.inputDraft(key, typed.insertDraft("\n"), enabled)
                else assertTrue(view.draftEnter(key, pressed, enabled))
                assertEquals("use @src/c ", view.drafts[key]?.text)
                assertNull(view.reference)
                assertNull(view.popup)
            }
            view.editDraft(key, typed)
            view.reference = assertNotNull(view.reference).copy(id = "files")
            assertTrue(view.draftEnter(key, Key.Enter, enabled, shift = true))
            assertEquals(typed.insertDraft("\n"), view.drafts[key])
            assertNull(view.reference)
            val selection = TextFieldValue("one two", TextRange(7, 4))
            view.editDraft(key, selection)
            assertTrue(view.draftEnter(key, Key.NumPadEnter, enabled, shift = true))
            assertEquals(TextFieldValue("one \n", TextRange(5)), view.drafts[key])
            assertNull(view.popup)
        }
        val draft = TextFieldValue("send", TextRange(4))
        view.editDraft(key, draft)
        assertFalse(view.draftEnter(key, Key.Tab, true))
        assertFalse(view.draftEnter("stale", Key.Enter, true))
        assertFalse(view.draftEnter(key, Key.Enter, false))
        view.inputDraft(key, draft.insertDraft("\n"), false)
        assertEquals(draft.insertDraft("\n"), view.drafts[key])
        assertNull(view.popup)
        for (pressed in listOf(Key.Enter, Key.NumPadEnter)) {
            view.editDraft(key, draft)
            assertTrue(view.draftEnter(key, pressed, true))
            assertEquals(VibeScreen.Models, view.popup, "Enter uses the same model selection as Send")
            assertEquals(draft, view.drafts[key])
            view.dismissPopup()
        }
    }

    @OptIn(InternalComposeUiApi::class)
    @Test fun hardwareSendShortcutsSubmitOncePerPressRegardlessOfEnterSetting() = runTest {
        val client = client()
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        val ready = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "a",
            projects = listOf(VibeProject("p", settings = vibeJson.parseToJsonElement("""{"main":{"model":"test"}}"""))))
        view.accept(view.host, ready)
        view.go(VibeScreen.Chat)
        val draft = TextFieldValue("send me", TextRange(7, 5))
        for (enabled in listOf(false, true)) {
            val focus = FocusRequester()
            val scene = CanvasLayersComposeScene(size = IntSize(640, 240), coroutineContext = coroutineContext)
            try {
                view.editDraft(view.key, draft)
                scene.setContent { view.DraftField(focus, false, false, false, enabled, {}, {}, {}, true, {}) }
                val canvas = Canvas(ImageBitmap(640, 240))
                scene.render(canvas, 0L)
                focus.requestFocus()
                testScheduler.runCurrent()
                var frame = 16_000_000L
                scene.render(canvas, frame)
                for (key in listOf(Key.Enter, Key.NumPadEnter)) for (ctrl in listOf(true, false)) {
                    val press = KeyEvent(key, KeyEventType.KeyDown, isCtrlPressed = ctrl, isMetaPressed = !ctrl)
                    val release = KeyEvent(key, KeyEventType.KeyUp)
                    val count = client.requests.size
                    view.accept(view.host, ready.copy(busy = true))
                    assertTrue(scene.sendKeyEvent(press))
                    view.accept(view.host, ready)
                    assertTrue(scene.sendKeyEvent(press))
                    assertEquals(count, client.requests.size)
                    assertEquals(draft, view.drafts[view.key])
                    scene.sendKeyEvent(release)
                    view.editDraft(view.key, draft)
                    assertTrue(scene.sendKeyEvent(press))
                    assertEquals(count + 1, client.requests.size)
                    assertEquals(command("send", "text" to draft.text, "yolo" to false).toString(), client.requests.last())
                    assertEquals(draft, view.drafts[view.key])
                    view.accept(view.host, ready.copy(ack = "request-${count + 1}"))
                    assertNull(view.drafts[view.key])
                    // Repeated downs must not send the next draft, even after a fast receipt.
                    view.editDraft(view.key, draft)
                    frame += 16_000_000L
                    scene.render(canvas, frame)
                    repeat(2) { assertTrue(scene.sendKeyEvent(press)) }
                    assertEquals(count + 1, client.requests.size)
                    scene.sendKeyEvent(release)
                }
            } finally { scene.close() }
        }
    }

    private val sendable = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "a",
        projects = listOf(VibeProject("p", settings = vibeJson.parseToJsonElement("""{"main":{"model":"test"}}"""))))

    private fun VibePanel.field() = nodes().single { it.config.contains(SemanticsActions.SetText) }
    private fun VibePanel.focusField() {
        assertTrue(field().config[SemanticsActions.RequestFocus].action!!.invoke())
        render()
    }
    // A mouse press moves the focus to the button first, which ends the composition. A touch on Android
    // leaves both in the field, like this action. AndroidVibeTest repeats it with real touches.
    private fun VibePanel.pressSend() {
        val button = nodes().vibeControl(t("vibe.send"))
        if (SemanticsProperties.Disabled !in button.config) assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
    }

    @Test fun firstSendPressDeliversTheTextTheKeyboardIsStillComposing() {
        // The low panel is what the keyboard leaves of a phone. The last case is the enlarged editor.
        for ((height, expanded) in listOf(132 to false, 300 to false, 640 to false, 360 to true)) for (running in listOf(false, true)) {
            val case = "$height expanded=$expanded running=$running"
            val client = client()
            val view = VibeMemory()
            view.host = client.host.id
            view.bind(client)
            val ready = if (running) sendable.copy(status = "running") else sendable
            view.accept(view.host, ready)
            view.go(VibeScreen.Chat)
            val key = view.key
            driveVibePanel(360, height, content = { view.Conversation(false) {} }) {
                if (expanded) { view.expandDraft(key); render() }
                focusField()
                type(CommitTextCommand("안녕 ", 1))
                type(SetComposingTextCommand("하", 1))
                type(SetComposingTextCommand("한", 1))
                assertEquals(TextRange(3, 4), view.drafts[key]?.composition, case)
                pressSend()
                assertEquals(1, client.requests.size, case)
                assertEquals("안녕 한", vibeJson.parseToJsonElement(client.requests.single()).str("text"), case)
                pressSend()
                assertEquals(1, client.requests.size, case)
                render()
                // A keyboard may finish the word or mark it again while the request is on its way.
                if (!expanded) type(FinishComposingTextCommand(), SetComposingRegionCommand(3, 4))
                view.accept(view.host, ready.copy(ack = "request-1"))
                assertNull(view.drafts[key], case)
                assertFalse(view.draftExpanded, case)
                render()
                assertEquals("", field().config[SemanticsProperties.EditableText].text, case)
                pressSend()
                assertEquals(1, client.requests.size, case)
            }
        }
    }

    @Test fun blockedSendPressKeepsTheComposingDraftAndNeverSendsItLater() {
        val client = client()
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        view.accept(view.host, sendable)
        view.go(VibeScreen.Chat)
        val key = view.key
        driveVibePanel(360, 300, content = { view.Conversation(false) {} }) {
            focusField()
            type(SetComposingTextCommand("한", 1))
            val draft = view.drafts[key]
            assertNotNull(draft?.composition)
            for (state in listOf(sendable.copy(connected = false), sendable.copy(busy = true), sendable.copy(status = "stopping"))) {
                view.accept(view.host, state)
                render()
                pressSend()
                view.send()
                assertTrue(client.requests.isEmpty())
                assertEquals(draft, view.drafts[key])
            }
            view.accept(view.host, sendable)
            render()
            assertTrue(client.requests.isEmpty())
            pressSend()
            assertEquals("한", vibeJson.parseToJsonElement(client.requests.single()).str("text"))
        }
    }

    @Test fun receiptKeepsWhatWasTypedAfterSendingAComposingDraft() {
        fun composing(text: String) = TextFieldValue(text, TextRange(text.length), TextRange(0, text.length))
        // Typing on, and typing the same word anew, both belong to the next message.
        for (edits in listOf(listOf("한글"), listOf("", "한"))) {
            val client = client()
            val view = VibeMemory()
            view.host = client.host.id
            view.bind(client)
            view.accept(view.host, sendable)
            view.go(VibeScreen.Chat)
            view.editDraft(view.key, composing("한"))
            view.send()
            assertEquals(1, client.requests.size)
            assertEquals(composing("한"), view.drafts[view.key])
            edits.forEach { view.editDraft(view.key, composing(it)) }
            view.accept(view.host, sendable.copy(ack = "request-1"))
            assertEquals(composing(edits.last()), view.drafts[view.key])
        }
    }

    @Test fun softEnterRetainsCommittedTextAndIgnoresCompositionAndMultilinePastes() {
        val view = VibeMemory()
        view.host = "lab"
        view.accept(view.host, VibeHostOverview(connected = true, project = "p"))
        view.go(VibeScreen.Chat)
        val key = view.key
        val prefix = "😀 "
        for ((word, final) in listOf("하" to "한", "한" to "한", "にほんご" to "日本語")) {
            val end = prefix.length + word.length
            val composing = TextFieldValue(prefix + word + "!", TextRange(end), TextRange(prefix.length, end))
            val committed = TextFieldValue(prefix + final + "!", TextRange(prefix.length + final.length))
            val newline = committed.insertDraft("\n")
            view.editDraft(key, composing)
            assertFalse(view.draftEnter(key, Key.Enter, true))
            assertFalse(view.draftEnter(key, Key.NumPadEnter, true, shift = true))
            assertFalse(view.draftEnter(key, Key.Enter, false, shortcut = true))
            assertEquals(composing, view.drafts[key])
            assertNull(composing.beforeSoftEnter(newline.copy(composition = composing.composition)))
            assertNull(composing.beforeSoftEnter(committed))
            assertEquals(committed, composing.beforeSoftEnter(newline))
            view.inputDraft(key, newline, true)
            assertEquals(committed, view.drafts[key])
            assertEquals(VibeScreen.Models, view.popup)
            view.dismissPopup()
        }
        val selected = TextFieldValue("a word b", TextRange(6, 2))
        assertEquals(selected, selected.beforeSoftEnter(selected.insertDraft("\n")))
        for (paste in listOf("a\nb", "text\n", "\n\n", "한글\n日本語\n", "\r\n")) {
            view.editDraft(key, selected)
            val next = selected.insertDraft(paste)
            assertNull(selected.beforeSoftEnter(next))
            view.inputDraft(key, next, true)
            assertEquals(next, view.drafts[key])
            assertNull(view.popup)
        }
        val existing = TextFieldValue("a\nb", TextRange(1))
        assertNull(existing.beforeSoftEnter(existing.copy(selection = TextRange(2))))
        assertNull(existing.beforeSoftEnter(TextFieldValue("a\nb\n", TextRange(4))))
        assertNull(existing.beforeSoftEnter(TextFieldValue("a\n\nb", TextRange(1, 2))))
        assertTrue(view.pendingDrafts.isEmpty())
    }

    @Test fun blockedEnterKeepsTheDraftAndSelectionWithoutOpeningThePicker() {
        val view = VibeMemory()
        view.host = "lab"
        view.go(VibeScreen.Chat)
        val ready = VibeHostOverview(connected = true, project = "p")
        val selected = TextFieldValue("keep this", TextRange(9, 5))
        for (state in listOf(ready.copy(connected = false), ready.copy(busy = true),
            ready.copy(status = "stopping"))) {
            view.accept(view.host, state)
            view.editDraft(view.key, selected)
            for (pressed in listOf(Key.Enter, Key.NumPadEnter)) {
                assertTrue(view.draftEnter(view.key, pressed, enterSends = true))
                assertFalse(view.draftEnter(view.key, pressed, enterSends = false))
            }
            view.inputDraft(view.key, selected.insertDraft("\n"), enterSends = true)
            assertEquals(selected, view.drafts[view.key])
            view.inputDraft(view.key, selected.insertDraft("\n"), enterSends = false)
            assertEquals(selected.insertDraft("\n"), view.drafts[view.key])
            assertNull(view.popup)
            for (enabled in listOf(false, true)) {
                view.editDraft(view.key, selected)
                assertTrue(view.draftEnter(view.key, Key.NumPadEnter, enabled, shortcut = true))
                assertEquals(selected, view.drafts[view.key])
                assertNull(view.popup)
                assertTrue(view.draftEnter(view.key, Key.Enter, enabled, shift = true))
                assertEquals(selected.insertDraft("\n"), view.drafts[view.key])
            }
        }
        view.accept(view.host, ready)
        view.editDraft(view.key, selected)
        view.openProject(view.host, "next")
        assertFalse(view.canSubmit)
        for (enabled in listOf(false, true)) {
            assertTrue(view.draftEnter(view.key, Key.Enter, enabled))
            assertTrue(view.draftEnter(view.key, Key.Enter, enabled, shortcut = true))
            view.inputDraft(view.key, selected.insertDraft("\n"), enabled)
            assertEquals(selected, view.drafts[view.key])
        }
        assertNull(view.popup)
        assertTrue(view.pendingDrafts.isEmpty())
    }

    @Test fun fileReferencesPreserveSelectionsCompositionAndRejectLateResponses() {
        val view = VibeMemory()
        val path = "src/한글 日本語.rs"
        val host = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
            projects = listOf(VibeProject(id = "p"), VibeProject(id = "next")))
        view.host = "studio"
        view.accept("studio", host)
        view.go(VibeScreen.Chat)
        val key = view.key
        val old = TextFieldValue("😀 old 끝", TextRange(6, 3))
        view.editDraft(key, old)
        assertTrue(view.startReference())
        assertEquals("😀 @ 끝", view.drafts[key]?.text)
        assertTrue(view.cancelReference(assertNotNull(view.reference)))
        assertEquals(old, view.drafts[key])
        view.editDraft(key, TextFieldValue("a@example.org", TextRange(13)))
        assertNull(view.reference)
        val query = "😀 @\"src/한글 日"
        val typed = TextFieldValue("$query 끝", TextRange(query.length))
        view.editDraft(key, typed)
        val search = assertNotNull(view.reference).copy(id = "req")
        assertEquals("src/한글 日", search.query)
        view.reference = search
        val result = host.copy(references = VibeReferences(id = "req", paths = listOf(path)))
        view.accept(view.host, result.copy(references = result.references?.copy(id = "previous")))
        assertFalse(view.pickReference(search, path))
        view.accept(view.host, result)
        for (word in listOf("한글", "にほんご")) {
            val composing = TextFieldValue("@$word", TextRange(word.length + 1), TextRange(1, word.length + 1))
            view.editDraft(key, composing)
            assertFalse(view.pickReference(search, path))
            assertFalse(view.cancelReference(search))
            assertFalse(view.startReference())
            assertFalse(view.attach("code"))
            assertEquals(composing, view.drafts[key])
        }
        view.editDraft(key, typed)
        assertFalse(view.pickReference(search, "outside"))
        assertTrue(view.pickReference(search, path))
        val inserted = "😀 @\"$path\" "
        assertEquals(TextFieldValue(inserted + "끝", TextRange(inserted.length)), view.drafts[key])
        assertNull(view.reference)
        val continued = "see @src/main.rs next"
        view.editDraft(key, TextFieldValue(continued, TextRange(continued.length)))
        assertNull(view.reference)
        view.editDraft(key, typed)
        val late = assertNotNull(view.reference).copy(id = "req")
        view.reference = late
        view.openProject("studio", "next")
        assertFalse(view.pickReference(late, path))
        view.accept(view.host, result)
        assertNull(view.reference)
        view.pending = null
        view.accept(view.host, host.copy(project = "next"))
        view.editDraft(key, TextFieldValue("late edit"))
        assertFalse(view.pickReference(late, path))
        assertNull(view.drafts[view.key])
        assertEquals(typed, view.drafts[key])
        assertTrue(view.pendingDrafts.isEmpty())
    }

    @Test fun lineReferencesAndCodeUseTheSelectedRangeWithoutAttachingTheNextLine() {
        val view = VibeMemory()
        view.host = "host"
        val text = "preface\n한글\n日本語\nlast"
        val doc = VibeDocument(file = "my files/한.rs", text = text)
        view.accept(view.host, VibeHostOverview(project = "p", detail = VibeDetail(document = doc)))
        val buffer = assertNotNull(view.current)
        val selected = TextFieldValue(text, TextRange(text.indexOf("last"), text.indexOf("한")))
        buffer.editor.change(selected)
        val before = TextFieldValue("앞 replace 뒤", TextRange(2, 9))
        val label = "@\"my files/한.rs\"#L2-L3"
        for (code in listOf(false, true)) {
            view.drafts[view.key] = before
            view.go(VibeScreen.Code)
            assertTrue(view.attachLines(view.key, buffer, code))
            val insert = if (code) "$label\n한글\n日本語\n" else label
            assertEquals("앞 $insert 뒤", view.drafts[view.key]?.text)
            assertEquals(VibeScreen.Code, view.screen)
            assertSame(buffer, view.current)
            assertEquals(selected, buffer.editor.value)
        }
        buffer.editor.change(selected.copy(composition = TextRange(8, 10)))
        assertFalse(view.attachLines(view.key, buffer, code = true))
        buffer.editor.change(selected.copy(selection = TextRange(8)))
        assertFalse(view.attachLines(view.key, buffer, code = true))
        assertTrue(view.attachLines(view.key, buffer, code = false))
        assertTrue(assertNotNull(view.drafts[view.key]).text.contains("#L2 "))
        assertFalse(view.attachLines("old", buffer, code = false))
    }

    @Test fun homeLogsUseHostScopedSequencesAndOpenTheRecordedChat() {
        val view = VibeMemory()
        val a = vibeJson.decodeFromString<VibeHostOverview>("""{
            "connected":true, "installed":true, "project":"selected", "conversation":"previous",
            "projects":[{"id":"p","name":"First"}],
            "events":[{"seq":7,"body":"selected chat only"}],
            "homeEvents":[{"seq":5,"project":"p","conversation":"archived","conversationName":"과거","time":null},
                {"seq":7,"project":"p","conversation":"c","conversationName":"A","time":50.0}]
        }""")
        val e = a.homeEvents.last().copy(project="q",conversation="d",conversationName="B")
        val b = a.copy(projects=listOf(VibeProject(id="q",name="Second")),homeEvents=listOf(e,e))
        view.host = "b"
        view.accept("b",b)
        view.accept("a",a)
        view.accept("b",b)
        view.go(VibeScreen.Chat)
        val previous = view.logState
        previous.tab = 2
        view.go(VibeScreen.Home)
        previous.filter = LogFilter(task="b:previous-task")
        previous.linkedTask = true
        view.go(VibeScreen.HomeLogs)
        assertTrue(view.onHome)
        val rows = view.homeLogRows()
        assertEquals(listOf("a:7","b:7","a:5"),rows.map { it.key })
        assertEquals(listOf("a · First · A","b · Second · B","a · First · 과거"),rows.map { it.source })
        assertEquals("",timeOf(rows.last().event.time))
        assertEquals(0,view.logState.tab)
        for (row in rows) {
            view.openHomeLog(row)
            assertEquals(VibeScreen.Chat, view.screen)
            assertEquals(row.host, view.host)
            assertEquals(row.event.project, view.pending.str("project"))
            assertEquals(row.event.conversation, view.pending.str("conversation"))
            assertEquals(JsonPrimitive(false), view.pending?.get("latest"))
            assertEquals("",view.task)
            assertEquals(2,previous.tab)
            view.accept(row.host,view.overview.copy(project=row.event.project,conversation=row.event.conversation))
            view.back()
            assertEquals(VibeScreen.HomeLogs,view.screen)
            assertNull(view.pending)
        }
        view.back()
        assertEquals(VibeScreen.Home,view.screen)
        view.bind(client("a"))
        view.tabs.resize(true, view)
        view.go(VibeScreen.HomeLogs)
        val row = rows.first()
        view.openHomeLog(row)
        view.submitSelection()
        assertEquals(row, view.openingLog)
        view.accept(row.host, a.copy(project = row.event.project, conversation = row.event.conversation, ack = "request-1"))
        assertNull(view.openingLog)
        assertFalse(view.loadingPage)
        assertEquals("a:p:c", view.tabs.selected?.key)
        view.back()
        assertEquals(VibeScreen.HomeLogs, view.screen)
    }
    @Test fun logFiltersScopeSearchAndBodyRequestsToTheVisibleHistory() {
        val view = VibeMemory()
        val event = VibeEvent(seq=7,project="p",conversation="c",task="work",kind="error",agent="Codex",
            body="first\n" + "한".repeat(300) + "Needle")
        val host = VibeHostOverview(connected=true, project="p", conversation="c", projects=listOf(VibeProject(id="p")),
            homeEvents=listOf(event.copy(truncated=true, body=event.body.take(240)), event.copy(seq=8, kind="tool", truncated=true)))
        view.accept("a",host)
        view.accept("b",host)
        val home = view.logState
        home.tab = 1
        home.filter = LogFilter("needle", "a:p", "Codex", "a:work", "error")
        val rows = view.homeLogRows()
        assertEquals(mapOf("a" to listOf(7L)), home.bodyRequests(rows))
        assertEquals(command("homeBody", "seqs" to JsonArray(listOf(JsonPrimitive(7L)))),host.homeRead(listOf(7L)))
        assertNull(host.copy(homeLoading=true).homeRead(listOf(7L)))
        assertNull(host.copy(homeEvents=listOf(event)).homeRead(listOf(7L)))
        assertNull(host.homeRead(null))
        val long = "x".repeat(2047) + "🍀".repeat(16000) + "\n".repeat(8000)
        val blocks = logBlocks(long)
        assertEquals(long,blocks.joinToString(""))
        assertTrue(blocks.all { it.length <= 2048 && !it.last().isHighSurrogate() })
        val full = rows.first { it.key == "a:7" }.copy(event=event)
        assertTrue(home.filter.matches(full, 1))
        assertTrue(home.filter.copy(query="FIRST").matches(full, 2))
        assertFalse(home.filter.copy(agent="other").matches(full, 1))
        assertFalse(home.filter.copy(task="a:another").matches(full, 0))
        assertFalse(home.filter.copy(kind="tool").matches(full, 0))
        assertFalse(LogFilter().matches(full.copy(event=event.copy(kind="tool")), 2))
        home.filter = LogFilter()
        assertTrue(home.bodyRequests(rows).isEmpty())
        home.detail = "b:7"
        assertEquals(mapOf("b" to listOf(7L)), home.bodyRequests(rows))
        view.host = "a"
        view.go(VibeScreen.Chat)
        val chat = view.logState
        chat.filter = LogFilter("chat")
        assertNotSame(home.list, chat.list)
        view.accept("a",host.copy(conversation="other"))
        assertEquals(LogFilter(),view.logState.filter)
        view.accept("a",host)
        assertEquals("chat",view.logState.filter.query)
        view.back()
        assertSame(home,view.logState)
        assertEquals(1,home.tab)
        val keys = (200 downTo 1).map { "a:$it" }
        home.updateAnchor(keys)
        home.list.requestScrollToItem(40, 11)
        val burst = (350 downTo 201).map { "a:$it" } + keys
        home.updateAnchor(burst)
        assertEquals(190,home.list.firstVisibleItemIndex)
        assertEquals(11,home.list.firstVisibleItemScrollOffset)
        home.updateAnchor(burst + "b:1")
        assertEquals(190,home.list.firstVisibleItemIndex)
        home.list.requestScrollToItem(0)
        home.updateAnchor(listOf("a:351") + burst)
        assertEquals(0,home.list.firstVisibleItemIndex)
    }
    @Test fun homeLogsIgnoreOfflineAndStaleRowsWithoutUsingSelectedChatEvents() {
        val view = VibeMemory()
        val event = VibeEvent(seq=4,project="p",conversation="c",body="preview")
        val state = VibeHostOverview(connected=true,installed=true,projects=listOf(VibeProject(id="p")),
            events=listOf(event.copy(body="full chat")),homeEvents=listOf(event))
        view.accept("a",state)
        val row = view.homeLogRows().single()
        view.go(VibeScreen.HomeLogs)
        view.openHomeLog(row)
        assertEquals(row,view.openingLog)
        view.accept("a",state.copy(connected=false))
        assertEquals(VibeScreen.HomeLogs,view.screen)
        assertNull(view.openingLog)
        assertNull(view.pending)
        assertTrue(view.homeLogRows().isEmpty())
        view.openHomeLog(row)
        assertTrue(view.onHome)
        assertNull(view.pending)
        view.accept("a",state)
        assertEquals(row,view.homeLogRows().single())
        // The connection may vanish between selection and submission.
        view.openHomeLog(row)
        view.submitSelection()
        assertEquals(VibeScreen.HomeLogs,view.screen)
        assertNull(view.pending)
        assertNull(view.openingLog)
        assertTrue(view.warning.isNotEmpty())
        view.accept("a",state.copy(homeEvents=listOf(event.copy(conversation="other"))))
        view.openHomeLog(row)
        assertNull(view.pending)
        view.accept("a",state.copy(homeEvents=emptyList()))
        assertTrue(view.homeLogRows().isEmpty())
        assertEquals("full chat",view.hosts["a"]?.events?.single()?.body)
        view.accept("a",state.copy(homeEvents=listOf(event.copy(project="missing"),event.copy(conversation=""))))
        assertTrue(view.homeLogRows().isEmpty())
    }
    @Test fun acknowledgedSavePreservesTheViewportAndDoesNotStealTheActiveTab() {
        val view = VibeMemory()
        view.host = "a"
        val file = VibeDocument(file = "one.rs", text = "base", revision = "one", editable = true)
        val state = VibeHostOverview(connected = true, project = "p", conversation = "c", detail = VibeDetail(document = file))
        view.accept("a", state)
        val first = assertNotNull(view.current)
        first.editing = true
        first.editor.change(TextFieldValue("edited"))
        first.vertical.dispatchRawDelta(210f)
        first.horizontal.dispatchRawDelta(25f)
        first.saving = "receipt"
        assertEquals("edited", first.editor.beginSave())
        val other = file.copy(file = "two.rs")
        view.documents[view.scope to other.file] = VibeBuffer(other)
        view.active[view.scope] = other.file
        val saved = file.copy(text = "edited", revision = "two")
        view.accept("a", state.copy(ack = "receipt", detail = VibeDetail(document = saved)))
        assertEquals(other, view.current?.base)
        view.active[view.scope] = file.file
        assertSame(first, view.current)
        assertFalse(first.editing || first.editor.dirty || first.editor.saving)
        assertEquals("two", first.base.revision)
        assertEquals(210, first.vertical.value)
        assertEquals(25, first.horizontal.value)
    }
    @Test fun saveReceiptAloneCannotReplaceAnEditedBuffer() {
        val file = VibeDocument(file="file", text="base", revision="one", editable=true)
        val external = file.copy(text="external", revision="two")
        for (detail in listOf(null, VibeDetail(document=external), VibeDetail(document=external.copy(file="other")))) {
            val view = VibeMemory()
            view.host = "lab"
            val ready = VibeHostOverview(connected=true, project="p", detail=VibeDetail(document=file))
            view.accept(view.host, ready)
            val buffer = assertNotNull(view.current)
            buffer.editing = true
            buffer.editor.change(TextFieldValue("mine"))
            buffer.saving = "save"
            assertEquals("mine", buffer.editor.beginSave())
            view.accept(view.host, ready.copy(ack="save", detail=detail))
            assertSame(buffer, view.documents[view.scope to file.file])
            assertEquals(file, buffer.base)
            assertEquals("mine", buffer.editor.value.text)
            assertFalse(buffer.editor.saving)
            assertTrue(buffer.editor.dirty && buffer.editing)
            assertNull(buffer.saving)
            assertNotNull(buffer.editor.error)
            if (detail?.document == external) assertEquals(external, buffer.latest)
        }
    }
    @Test fun legacySettingsStayManualAndOptInRoundTrips() {
        val json = Json { encodeDefaults = true }
        val old = json.decodeFromString<Preferences>("{}")
        assertTrue(old.androidSidebarOrder.isEmpty())
        assertFalse(json.encodeToString(old).contains("androidSidebarOrder"))
        assertFalse(old.vibeMode)
        assertFalse(old.vibeEnterSends)
        assertFalse(json.encodeToString(old).contains("vibeMode"))
        assertFalse(json.encodeToString(old).contains("vibeEnterSends"))
        assertTrue(json.decodeFromString<Preferences>(json.encodeToString(old.copy(vibeMode = true))).vibeMode)
        assertTrue(json.decodeFromString<Preferences>(json.encodeToString(old.copy(vibeEnterSends = true))).vibeEnterSends)
        assertTrue(old.vibeFastConsent.isEmpty())
        assertFalse(json.encodeToString(old).contains("vibeFastConsent"))
        val agreed = mapOf("lab" to listOf("Claude"))
        assertEquals(agreed, json.decodeFromString<Preferences>(json.encodeToString(old.copy(vibeFastConsent = agreed))).vibeFastConsent)
        // An unanswered first setup is not the same as a declined one.
        assertNull(old.vibeYolo)
        assertFalse(json.encodeToString(old).contains("vibeYolo"))
        for (answer in listOf(true, false))
            assertEquals(answer, json.decodeFromString<Preferences>(json.encodeToString(old.copy(vibeYolo = answer))).vibeYolo)
    }
    @Test fun semanticSnapshotsPreserveApprovalRevisions() {
        val state = vibeJson.decodeFromString<VibeHostOverview>("""{
            "version":19,"project":"one","conversation":"two","connected":true,
            "approvals":[{"id":"tool-a","revision":17,"kind":"permission","body":"Write"}]
        }""")
        assertEquals(17L,state.approvals.single().revision)
        assertEquals(1,VibeSummary(status="failed",approvals=1).priority())
        assertEquals(2,VibeSummary(status="failed").priority())
        assertEquals(3,VibeSummary(status="running").priority())
        assertEquals(4,VibeSummary(status="done").priority())
        val view=VibeMemory()
        view.host="a"
        view.accept("a",state)
        view.go(VibeScreen.Chat)
        view.go(VibeScreen.Approval)
        view.back()
        assertEquals(VibeScreen.Chat,view.screen)
        assertEquals("a:one:two",view.key)
    }
    @Test fun overviewKeepsRunStatusAlongsideCurrentAndEarlierChanges() = withIdeModel { model ->
        val state = vibeJson.decodeFromString<VibeHostOverview>("""{
            "connected":true, "projects":[{"id":"p","name":"Project"}],
            "summaries":[
                {"project":"p","conversation":"a","name":"Earlier","status":"done","reviews":2,
                 "previousReviews":2,"originalChanged":true,"done":1,"total":1},
                {"project":"p","conversation":"b","name":"Mixed","status":"done","reviews":3,
                 "previousReviews":1,"applied":2},
                {"project":"p","conversation":"c","name":"Live","status":"running","reviews":1,"applying":1},
                {"project":"p","conversation":"d","name":"Older runner","status":"waiting","reviews":1}
            ]
        }""")
        assertEquals(listOf(4, 1, 3, 1), state.summaries.map { it.priority() })
        assertEquals(2, state.summaries.first().copy(status = "failed").priority())
        assertEquals(1, state.summaries.first().copy(approvals = 1).priority())
        for ((width, scale) in listOf(320 to 1.4f, 840 to 1f)) {
            val view = VibeMemory()
            view.accept("lab", state)
            inspectVibePanel(width, 1200, scale, { Column { view.Overview(model, {}, false) } }) { nodes ->
                fun labels(name: String) = nodes.vibeControl(name).config[SemanticsProperties.Text].map { it.text }
                val earlier = labels("Earlier")
                assertTrue("✓ ${t("vibe.done")}" in earlier && "1/1" in earlier)
                assertTrue(t("vibe.summary_original") in earlier)
                assertTrue(tr("vibe.summary_previous", 2) in earlier)
                assertFalse(tr("vibe.summary_review", 2) in earlier)
                val mixed = labels("Mixed")
                assertTrue("✓ ${t("vibe.done")}" in mixed)
                assertTrue(tr("vibe.summary_previous", 1) in mixed)
                assertTrue(tr("vibe.summary_review", 2) in mixed && tr("vibe.summary_applied", 2) in mixed)
                assertTrue(tr("vibe.summary_applying", 1) in labels("Live"))
                assertTrue(tr("vibe.summary_review", 1) in labels("Older runner"))
                assertTrue("◆ ${t("vibe.summary_waiting")}" in labels("Older runner"))
                val row = nodes.vibeControl("Earlier")
                assertTrue(row.boundsInRoot.right <= width && row.boundsInRoot.height >= 56)
                assertTrue(row.config[SemanticsActions.OnClick].action!!.invoke())
                assertEquals("a", view.pending?.str("conversation"))
            }
        }
    }

    @Test fun navigationKeepsTheConversationAndProtectsImeComposition() {
        val view = VibeMemory()
        view.host = "first"
        view.accept("first",VibeHostOverview(project="p",conversation="chat"))
        view.go(VibeScreen.Chat)
        // Wide screens keep every page for their previous and next buttons.
        view.tabs.resize(true, view)
        val original = TextFieldValue("한", composition=androidx.compose.ui.text.TextRange(0,1))
        view.drafts[view.key] = original
        assertFalse(view.attach("snippet"))
        view.openProject("second","p","different")
        view.back()
        assertEquals("first:p:chat",view.key)
        assertEquals(original,view.drafts[view.key])
        assertNull(view.pending)
        view.openProject("first","p","another")
        view.accept("first",VibeHostOverview(project="p",conversation="another"))
        view.back()
        assertEquals("chat",view.pending.str("conversation"))
    }
    @Test fun phoneBackLeavesTabsAndProjectsByDepthOnly() {
        val view = VibeMemory()
        view.host = "a"
        val doc = VibeDocument(file = "one.rs", text = "base", revision = "one")
        val state = VibeHostOverview(project = "p", conversation = "c", connected = true, installed = true)
        view.accept("a", state)
        fun back(vararg screens: VibeScreen) {
            for (screen in screens) { view.back(); assertEquals(screen, view.screen) }
        }
        view.go(VibeScreen.HomeLogs)
        view.go(VibeScreen.Chat)
        for (tab in listOf(VibeScreen.Files, VibeScreen.Changes, VibeScreen.Terminal, VibeScreen.Logs, VibeScreen.Files,
            VibeScreen.Chat, VibeScreen.Changes)) view.go(tab, tab = true)
        back(VibeScreen.HomeLogs, VibeScreen.Home)

        // A page opened from the open one is a step deeper. A tab drops all of those steps.
        view.go(VibeScreen.Chat)
        view.go(VibeScreen.Tasks)
        view.go(VibeScreen.Logs)
        back(VibeScreen.Tasks, VibeScreen.Chat)
        view.go(VibeScreen.Changes)
        view.go(VibeScreen.Diff)
        // The review returns to its list by itself when the host has no more to show.
        view.go(VibeScreen.Changes)
        back(VibeScreen.Chat)
        view.go(VibeScreen.Changes, tab = true)
        view.go(VibeScreen.Diff)
        back(VibeScreen.Changes)
        view.go(VibeScreen.Diff)
        view.go(VibeScreen.Files, tab = true)
        back(VibeScreen.Home)

        // An open file keeps its folder below, whether a tab or the folder opened it.
        view.go(VibeScreen.Chat)
        view.accept("a", state.copy(detail = VibeDetail(document = doc)))
        view.go(VibeScreen.Code, tab = true)
        assertNotNull(view.current)
        back(VibeScreen.Files, VibeScreen.Home)
        view.go(VibeScreen.Chat)
        view.go(VibeScreen.Files, tab = true)
        view.go(VibeScreen.Code)
        view.closeFile(view.scope to doc.file)
        assertEquals(VibeScreen.Chat, view.screen)
        back(VibeScreen.Home)

        // Another project or chat replaces the open one.
        view.openProject("a", "p", "c")
        view.openProject("b", "q", "other")
        view.openProject("a", "p", "third")
        back(VibeScreen.Home)
    }
    @Test fun modelPickerSearchesEveryAgentAndNarrowsToOne() {
        fun models(vararg names: String) = names.associateWith { emptyList<String>() }
        val agents = listOf(VibeAgent("Codex", active = true, models = models("gpt-5", "gpt-5-mini")),
            VibeAgent("Agy", active = true, models = models("claude-sonnet", "gemini-pro")),
            VibeAgent("Claude", active = false, models = models("sonnet")))
        fun names(query: String) = agents.filter { it.selectable }.flatMap { it.modelsMatching(query).keys }
        assertEquals(listOf("gpt-5", "gpt-5-mini", "claude-sonnet", "gemini-pro"), names("  "))
        assertEquals(listOf("gpt-5-mini"), names("MINI  gpt"))
        assertEquals(listOf("claude-sonnet", "gemini-pro"), names("agy"))
        assertEquals(listOf("claude-sonnet"), names("sonnet"))
        assertEquals(emptyList(), names("codex sonnet"))

        val view = VibeMemory()
        view.host = "lab"
        view.accept("lab", VibeHostOverview(connected = true, installed = true, project = "p",
            projects = listOf(VibeProject("p")), agents = agents))
        view.go(VibeScreen.Chat)
        view.picker = "chat"
        for ((width, height) in listOf(320 to 520, 680 to 320, 640 to 150)) {
            view.go(VibeScreen.Models)
            inspectVibePanel(width, height, content = { view.ModelPicker() }) { nodes ->
                fun shown(label: String) = nodes.any { node ->
                    node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true
                }
                val search = nodes.single { it.config.contains(SemanticsActions.SetText) }.boundsInRoot
                assertTrue(search.height >= 48 && search.right <= width && search.bottom <= height, "$width x $height $search")
                assertTrue(shown("Codex"))
                // Above a keyboard in landscape only the search and its results are left.
                assertEquals(height >= 200, shown("${t("vibe.all")} 4"))
                assertEquals(height >= 200, shown("AGY 2"))
                assertFalse(shown("Claude 1"))
                if (height == 520) {
                    assertTrue(nodes.first { node -> node.config.contains(SemanticsActions.OnClick) &&
                        node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == t("vibe.use_model") } == true
                    }.config[SemanticsActions.OnClick].action!!.invoke())
                    assertEquals("gpt-5", view.composerChoice.str("model"))
                    assertNull(view.popup)
                }
            }
        }
    }
    @Test fun onlyMatchingAcknowledgementClearsUnchangedDraft() {
        val view=VibeMemory()
        view.host="a"
        val base=VibeHostOverview(project="p",conversation="c",connected=true,installed=true)
        view.accept("a",base)
        val key=view.key
        val draft=PendingDraft("ack",key,"private")
        view.drafts[key]=TextFieldValue(assertNotNull(draft.value))
        view.pendingDrafts["a"]=draft
        view.accept("a",base.copy(busy=true))
        view.accept("a",base.copy(error="uncertain",connected=false))
        assertEquals(draft.value,view.drafts[key]?.text)
        view.pendingDrafts["a"]=draft
        view.accept("a",base.copy(ack="ack",error="refused"))
        assertEquals(draft.value,view.drafts[key]?.text)
        view.pendingDrafts["a"]=draft
        view.drafts[key]=TextFieldValue("next")
        view.accept("a",base.copy(ack="ack"))
        assertEquals("next",view.drafts[key]?.text)
        view.pendingDrafts["a"]=draft.copy(id="next",value="next")
        view.accept("a",base.copy(ack="next",conversation="other"))
        assertEquals("next",view.drafts[key]?.text)
        view.pendingDrafts["a"]=draft.copy(id="confirmed",value="next")
        view.accept("a",base.copy(ack="confirmed"))
        assertNull(view.drafts[key])
    }
    @Test fun firstMessageChoicesAreScopedAndSurviveFailedOrEditedDrafts() {
        val view = VibeMemory()
        val settings = Json.parseToJsonElement("""{"main":{"agent":"Codex","model":"a","effort":"high"},"orchestrate":true}""")
        val profile = Json.parseToJsonElement("""{"agent":"Codex","model":"b","effort":"low"}""").jsonObject
        val base = VibeHostOverview(connected=true, installed=true, project="one",
            projects=listOf("one","two").map { VibeProject(id=it, settings=settings) },
            conversations=listOf(VibeConversation(id="existing",orchestrate=1)))
        view.host = "a"
        view.accept("a",base)
        view.picker = "chat"
        view.chooseProfile(profile)
        assertEquals(1,view.level)
        view.chooseLevel(2)
        val options = assertNotNull(view.initialOptions)
        assertEquals(profile,options["profile"])
        assertEquals(JsonPrimitive(2),options["orchestrate"])
        assertEquals(settings,view.project?.settings)
        val key = view.key
        view.drafts[key] = TextFieldValue("first")
        view.accept("a",base.copy(project="two"))
        assertNull(view.initialOptions)
        assertNull(view.drafts[view.key])
        assertEquals(1,view.level)
        view.host = "b"
        view.accept("b",base)
        assertNull(view.initialOptions)
        view.host = "a"
        view.accept("a",base.copy(conversation="existing"))
        assertEquals(1,view.level)
        assertEquals("Codex · a · high",view.composerProfile)
        view.accept("a",base)
        assertEquals(2,view.level)
        assertEquals("Codex · b · low",view.composerProfile)
        val sent = PendingDraft("receipt",key,"first",options)
        view.pendingDrafts["a"] = sent
        view.accept("a",base.copy(error="stale"))
        assertEquals(options,view.initialOptions)
        assertEquals("first",view.drafts[key]?.text)
        view.pendingDrafts["a"] = sent
        view.drafts[key] = TextFieldValue("next")
        view.accept("a",base.copy(ack="receipt",conversation="new"))
        view.accept("a",base)
        assertEquals(options,view.initialOptions)
        assertEquals("next",view.drafts[key]?.text)
        view.pendingDrafts["a"] = sent.copy(id="second",value="next")
        view.accept("a",base.copy(ack="second",conversation="another"))
        view.accept("a",base)
        assertNull(view.drafts[key])
        assertNull(view.initialOptions)
        assertEquals(1,view.level)
        assertEquals("Codex · a · high",view.composerProfile)
    }
    private fun fastState(conversation: String = "c") = vibeJson.decodeFromString<VibeHostOverview>(
        """{"version":1,"connected":true,"installed":true,"project":"p","conversation":"$conversation",
        "projects":[{"id":"p","settings":{"main":{"agent":"Codex","model":"a"}}},{"id":"q"}],
        "conversations":[{"id":"c"}],
        "fast":{"Claude":{"models":["b"]},"Codex":{"models":["a"],"session":"s"},"Grok":{}}}""")

    @Test fun fastNotesTellASavedChoiceFromWhatTheProviderConfirmed() {
        fun note(on: Boolean, applied: Boolean?, pending: Boolean, model: String = "", main: String = "a", running: Boolean = true,
                 cooldown: Boolean = false) =
            FastAgent("Codex", VibeFast(listOf("a"), on, applied, pending, cooldown, model), on).note(main, running)
        // Runners before the field never report a cooldown.
        val old = vibeJson.decodeFromString<VibeFast>("""{"models":["a"],"enabled":true,"applied":false,"pending":true,"model":"a"}""")
        assertFalse(old.cooldown)
        assertEquals(t("vibe.fast_waiting"), FastAgent("Codex", old, true).note("a", true))
        val paused = vibeJson.decodeFromString<VibeFast>("""{"models":["a"],"enabled":true,"applied":false,"cooldown":true,"model":"a"}""")
        assertEquals(t("vibe.fast_cooldown"), FastAgent("Codex", paused, true).note("a", true))
        // Display priority only: a reported cooldown wins without an applied value, but not over a confirmed Fast.
        // The runner clears it when the task ends, though the provider's limit may go on.
        assertEquals(t("vibe.fast_cooldown"), note(true, null, false, running = false, cooldown = true))
        assertEquals(t("vibe.fast_applied"), note(true, true, false, "a", cooldown = true))
        assertEquals("", note(false, false, false, "a", cooldown = true))
        assertEquals("", note(false, null, false))
        assertEquals(t("vibe.fast_ready"), note(true, null, false, running = false))
        assertEquals(t("vibe.fast_next"), note(true, null, true, "a"))
        assertEquals(t("vibe.fast_checking"), note(true, null, false, "a"))
        assertEquals(t("vibe.fast_applied"), note(true, true, false, "a"))
        assertEquals(t("vibe.fast_waiting"), note(true, false, true, "a"))
        assertEquals(t("vibe.fast_ending"), note(false, true, true, "a"))
        assertEquals(t("vibe.fast_ending"), note(false, null, true, "a"))
        assertEquals(t("vibe.fast_ready"), note(true, null, false, main = ""))
        assertEquals(tr("vibe.fast_model", "b"), note(true, null, false, main = "b"))
        assertEquals(t("vibe.fast_unavailable"), FastAgent("Codex", VibeFast(enabled = true), true).note("a", false))
    }
    @Test fun fastProvidersAreChosenAloneAndClaudeAsksBeforeItsFirstUse() {
        val client = client()
        val agreed = mutableSetOf<Pair<String, String>>()
        val view = VibeMemory(fastAgreed = { host, agent -> host to agent in agreed },
            agreeFast = { host, agent -> agreed += host to agent; true })
        view.host = client.host.id
        view.bind(client)
        val idle = fastState()
        val running = idle.copy(status = "running", run = "r")
        fun menu(check: (List<SemanticsNode>) -> Unit) = inspectVibePanel(336, 700, content = { view.FastMenu {} }, check = check)
        fun press(agent: String) = menu { nodes ->
            val row = nodes.vibeControl(agent)
            assertEquals(Role.Switch, row.config[SemanticsProperties.Role])
            assertTrue(row.config[SemanticsActions.OnClick].action!!.invoke())
        }
        view.accept(view.host, running)
        menu { nodes ->
            val texts = nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertTrue(texts.containsAll(listOf(t("vibe.fast_hint"), t("vibe.fast_cost"), "Codex", "Claude")))
            // Without a supported model there is nothing to choose.
            assertTrue("Grok Build" !in texts && "AGY" !in texts)
            assertTrue(nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.ToggleableState) }.all { it == ToggleableState.Off })
        }
        press("Codex")
        assertEquals(command("fast", "project" to "p", "conversation" to "c", "agent" to "Codex", "enabled" to true,
            "run" to "r", "session" to "s").toString(), client.requests.single())
        assertNull(view.prompt)

        view.accept(view.host, running)
        press("Claude")
        assertEquals(t("vibe.fast_claude"), assertNotNull(view.prompt).context)
        view.prompt = null
        assertEquals(1, client.requests.size)
        assertTrue(agreed.isEmpty())
        // An answer streams on while the notice is being read.
        press("Claude")
        view.accept(view.host, running.copy(version = 9))
        assertNotNull(view.prompt).confirm("")
        assertEquals("Claude", vibeJson.parseToJsonElement(client.requests.last()).str("agent"))
        assertEquals(setOf(view.host to "Claude"), agreed)
        view.prompt = null
        view.accept(view.host, running)
        press("Claude")
        assertNull(view.prompt)
        assertEquals(3, client.requests.size)

        // Neither another run nor another connection inherits an open notice.
        for (change in listOf({ view.accept(view.host, idle) }, { client.generation++; view.bind(client); view.accept(view.host, running) })) {
            agreed.clear()
            view.accept(view.host, running)
            view.chooseFast("Claude", true)
            val notice = assertNotNull(view.prompt)
            change()
            notice.confirm("")
            assertEquals(t("vibe.stale"), view.warning)
            assertEquals(3, client.requests.size)
            assertTrue(agreed.isEmpty())
            view.prompt = null
            view.warning = ""
        }

        // Support can end while the choice is on. It can only be taken back then.
        view.pending = null
        view.accept(view.host, idle.copy(fast = mapOf("Codex" to VibeFast(enabled = true))))
        menu { nodes ->
            assertTrue(nodes.none { it.config.contains(SemanticsProperties.ToggleableState) })
            assertTrue(nodes.vibeControl(t("vibe.fast_off")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertEquals("false", vibeJson.parseToJsonElement(client.requests.last()).str("enabled"))
        assertNull(idle.copy(status = "stopping", run = "r").fastRequest("Codex", true))
        assertNull(idle.copy(conversations = listOf(VibeConversation("c", archived = 1))).fastRequest("Codex", true))
    }
    @Test fun fastConsentOnlyCountsWhenSavedAndForTheTargetItWasOpenedFor() {
        val client = client()
        val agreed = mutableSetOf<Pair<String, String>>()
        var saves = true
        val view = VibeMemory(fastAgreed = { host, agent -> host to agent in agreed },
            agreeFast = { host, agent -> saves && agreed.add(host to agent) })
        view.host = client.host.id
        view.bind(client)
        val running = fastState().copy(status = "running", run = "r")
        val draft = fastState("")
        fun refused(case: String, start: VibeHostOverview, reason: String = t("vibe.stale"), change: () -> Unit) {
            view.pending = null
            view.accept(view.host, start)
            view.chooseFast("Claude", true)
            val notice = assertNotNull(view.prompt, case)
            view.prompt = null
            view.warning = ""
            change()
            notice.confirm("")
            assertEquals(reason, view.warning, case)
            assertTrue(agreed.isEmpty(), case)
            view.pending = null
            view.accept(view.host, start)
            assertTrue(client.requests.isEmpty(), case)
            assertTrue(view.fastChoices.none { it.on }, case)
        }
        fun change(state: VibeHostOverview) = { view.accept(view.host, state) }
        fun VibeHostOverview.claude(state: VibeFast) = copy(fast = fast + ("Claude" to state))
        refused("other project", running, change = change(running.copy(project = "q")))
        refused("other chat", running, change = change(running.copy(conversation = "d", conversations = listOf(VibeConversation("d")))))
        refused("archived", running, change = change(running.copy(conversations = listOf(VibeConversation("c", archived = 1)))))
        refused("run ended", running, change = change(running.copy(status = "", run = "")))
        refused("other run", running, change = change(running.copy(run = "s")))
        refused("stopping", running, change = change(running.copy(status = "stopping")))
        refused("session", running, change = change(running.claude(VibeFast(listOf("b"), session = "t"))))
        refused("turn model", running, change = change(running.claude(VibeFast(listOf("b"), model = "b"))))
        refused("busy", running, change = change(running.copy(busy = true)))
        refused("offline", running, change = change(running.copy(connected = false)))
        refused("loading", running) { view.pending = command("snapshot", "project" to "q") }
        refused("support", running, t("vibe.fast_unavailable"), change(running.claude(VibeFast())))
        refused("unsupported", running, tr("vibe.fast_model", "x"), change(running.claude(VibeFast(listOf("b"), model = "x"))))
        refused("draft project", draft, change = change(draft.copy(project = "q")))
        refused("draft busy", draft, change = change(draft.copy(busy = true)))
        refused("draft sent", draft, change = change(fastState()))
        refused("draft support", draft, t("vibe.fast_unavailable"), change(draft.claude(VibeFast())))
        // The same page can hold another draft, such as a restored one.
        refused("draft text", draft) { view.updateDraft(TextFieldValue("restored")) }
        refused("draft options", draft) { view.chooseLevel(2) }

        // A failed save leaves nothing behind, and nothing is sent later on its own.
        saves = false
        refused("save", running, "") {}
        refused("draft save", draft, "") {}
        saves = true
        // It does not even ask for a model without Fast mode.
        view.accept(view.host, running.claude(VibeFast(listOf("b"), model = "x")))
        view.chooseFast("Claude", true)
        assertNull(view.prompt)
        assertEquals(tr("vibe.fast_model", "x"), view.warning)
        assertTrue(client.requests.isEmpty())

        // The version of a streaming answer is not a change of the target.
        view.accept(view.host, draft)
        view.chooseFast("Claude", true)
        view.accept(view.host, draft.copy(version = 9))
        assertNotNull(view.prompt).confirm("")
        assertEquals(setOf(view.host to "Claude"), agreed)
        assertEquals(listOf("Claude"), view.fastChoices.filter { it.on }.map { it.agent })
    }
    @Test fun fastConsentThatCannotBeSavedIsTakenBackAndExplained() {
        val directory = java.nio.file.Files.createTempDirectory("dgl-vibe-fast").toFile()
        val keys = object : KeyTools {
            override fun ed25519(): GeneratedKey = error("unused")
            override fun publicKey(credential: Credential): String = error("unused")
        }
        val model = AppModel(LocalRepository(directory), MemoryCredentialStore(), "test", keys) { _, _, _, _ ->
            error("unexpected connection")
        }
        try {
            val agreed = mapOf("lab" to listOf("Claude"))
            assertTrue(model.vibe.agreeFast("lab", "Claude"))
            assertEquals(agreed, LocalRepository(directory).read().preferences.vibeFastConsent)
            // A directory in place of the settings file makes every write fail.
            val file = java.io.File(directory, "settings.json")
            assertTrue(file.delete() && java.io.File(file, "blocked").mkdirs())
            assertFalse(model.vibe.agreeFast("other", "Claude"))
            assertTrue(model.vibe.warning.isNotEmpty())
            assertFalse(model.vibe.fastAgreed("other", "Claude"))
            assertEquals(agreed, model.local.value.preferences.vibeFastConsent)
        } finally {
            model.close()
            directory.deleteRecursively()
        }
    }
    @Test fun fastChoicesOfANewChatStayWithItAndOnlySendSupportedProviders() {
        val client = client()
        val view = VibeMemory(fastAgreed = { _, _ -> true })
        view.host = client.host.id
        view.bind(client)
        val draft = fastState("")
        view.accept(view.host, draft)
        assertNull(view.initialOptions)
        view.chooseFast("Codex", true)
        view.chooseFast("Claude", true)
        assertEquals<JsonElement?>(vibeJson.parseToJsonElement("""{"fast":{"Codex":true,"Claude":true}}"""), view.initialOptions)
        view.chooseFast("Claude", false)
        view.chooseFast("Codex", false)
        assertNull(view.initialOptions)
        view.chooseFast("Codex", true)
        view.chooseFast("Claude", true)
        assertTrue(client.requests.isEmpty())
        view.accept(view.host, draft.copy(project = "q"))
        assertTrue(view.fastChoices.none { it.on })
        view.accept(view.host, draft.copy(fast = draft.fast + ("Codex" to VibeFast())))
        assertEquals(listOf("Codex", "Claude"), view.fastChoices.filter { it.on }.map { it.agent })
        view.updateDraft(TextFieldValue("first"))
        view.send()
        val sent = vibeJson.parseToJsonElement(client.requests.single())
        assertEquals<JsonElement?>(vibeJson.parseToJsonElement("""{"fast":{"Claude":true}}"""), sent.getField("initial"))
        val key = "${view.host}:p:"
        view.accept(view.host, fastState().copy(ack = "request-1"))
        assertNull(view.drafts[key])
        view.accept(view.host, draft)
        assertNull(view.initialOptions)
    }
    @Test fun fastButtonStaysReachableAndLeavesTheOtherControlsAlone() {
        for (running in listOf(false, true)) for ((width, height, scale) in listOf(Triple(280, 460, 1f), Triple(320, 520, 2f),
            Triple(360, 460, 1.5f), Triple(411, 640, 1f), Triple(640, 480, 1f), Triple(840, 480, 1f))) {
            fun show(fast: Map<String, VibeFast>, check: VibePanel.() -> Unit) {
                val view = VibeMemory()
                view.host = "lab"
                view.go(VibeScreen.Chat)
                view.accept(view.host, fastState().copy(fast = fast, status = if (running) "running" else "", run = "r"))
                driveVibePanel(width, height, scale, { view.Conversation(false, true, {}) {} }, check)
            }
            val size = "$width x $height ($scale) $running"
            fun VibePanel.controls() = buildList {
                add(nodes().vibeControl(t("vibe.send")).boundsInRoot)
                if (running) add(nodes().vibeControl(t("vibe.stop")).boundsInRoot)
                add(nodes().single { it.config.contains(SemanticsActions.SetText) }.boundsInRoot)
                add(nodes().vibeControl("${t("vibe.yolo_short")} ${t("vibe.on")}").boundsInRoot)
            }
            var fixed = emptyList<androidx.compose.ui.geometry.Rect>()
            show(emptyMap()) {
                fixed = controls()
                assertTrue(nodes().none { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t("vibe.fast_mode")) == true })
            }
            show(fastState().fast) {
                // Large text can wrap the row above differently, which moves Stop and the field as a whole.
                val now = controls()
                assertEquals(listOf(fixed.first(), fixed.last()), listOf(now.first(), now.last()), size)
                assertEquals(fixed.map { listOf(it.left, it.width, it.height) }, now.map { listOf(it.left, it.width, it.height) }, size)
                now.forEachIndexed { i, bounds ->
                    assertTrue(bounds.top >= 0 && bounds.right <= width && bounds.bottom <= height, "$size $bounds")
                    assertTrue(now.drop(i + 1).none(bounds::overlaps), "$size $bounds")
                }
                val chip = nodes().single { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t("vibe.fast_mode")) == true }
                assertTrue(chip.boundsInRoot.width >= 47.5f && chip.boundsInRoot.height >= 48, "$size ${chip.boundsInRoot}")
                assertTrue(now.none(chip.boundsInRoot::overlaps), "$size ${chip.boundsInRoot}")
                assertEquals("Codex ${t("vibe.off")} · Claude ${t("vibe.off")}", chip.config[SemanticsProperties.StateDescription])
                assertTrue(chip.config[SemanticsActions.OnClick].action!!.invoke())
                // The menu grows while it opens.
                repeat(20) { render() }
                val row = nodes().vibeControl("Claude").boundsInRoot
                assertTrue(row.left >= 0 && row.right <= width && row.height >= 48, "$size $row")
            }
        }
    }
    @Test fun collaborationLevelsExplainTheirCostAndNeedRoles() {
        val client = client()
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        fun state(roles: String, level: Int = 2, main: String = "Codex") = VibeHostOverview(connected = true, installed = true,
            project = "p", conversation = "c", conversations = listOf(VibeConversation(id = "c", orchestrate = level)),
            projects = listOf(VibeProject("p", settings = vibeJson.parseToJsonElement(
                """{"main":{"agent":"$main"},"orchestrate":true,"discuss":false,"roles":$roles}"""))))
        fun texts(yolo: Boolean = false, project: Boolean = false): List<String> {
            val found = mutableListOf<String>()
            inspectVibePanel(320, 900, content = { view.TeamChoices(project, yolo) }) { nodes ->
                nodes.forEach { node -> node.config.getOrNull(SemanticsProperties.Text)?.forEach { found += it.text } }
            }
            return found
        }
        view.accept(view.host, state("{}"))
        texts().let {
            assertTrue(t("vibe.team_empty") in it)
            assertFalse(t("vibe.team_cost") in it)
        }
        view.accept(view.host, state("""{"ux":{"agent":"Claude"}}"""))
        texts().let {
            assertTrue(t("vibe.team_single") in it && t("vibe.team_cost") in it)
            assertFalse(t("vibe.team_cost_talk") in it)
        }
        view.accept(view.host, state("""{"ux":{"agent":"Claude"},"core":{"agent":"AGY"}}"""))
        texts().let {
            assertTrue(listOf("vibe.team_cost", "vibe.team_cost_talk", "vibe.team_ask").all { key -> t(key) in it })
            assertTrue(it.containsAll(listOf("ux", "core", "Codex", "Claude", "AGY")))
        }
        // The project's own default is still one step lower, and YOLO starts plans without asking.
        texts(yolo = true, project = true).let {
            assertTrue(t("vibe.team_auto") in it)
            assertFalse(t("vibe.team_cost_talk") in it)
        }
        // The CLI's own agents need no roles, but a main agent that has them.
        val native = "3  ${t("vibe.level_3")}"
        assertTrue(native in texts())
        view.accept(view.host, state("{}", main = "Grok"))
        assertFalse(native in texts())
        view.accept(view.host, state("{}", level = 3, main = "Grok"))
        texts().let { assertTrue(native in it && t("vibe.team_native_missing") in it && t("vibe.team_native") !in it) }
        view.accept(view.host, state("""{"ux":{"agent":"Claude"}}""", level = 3, main = "Claude"))
        texts().let {
            assertTrue(t("vibe.team_native") in it && t("vibe.team_native_cost") in it)
            assertFalse(listOf("vibe.team_cost", "vibe.team_single", "vibe.team_ask").any { key -> t(key) in it } || "ux" in it)
        }
        assertEquals(listOf(3, 0, 2), listOf("\"native\":true", "\"native\":false", "\"orchestrate\":true,\"discuss\":true,\"native\":true")
            .map { collaborationLevel(vibeJson.parseToJsonElement("{$it}")) })
        view.accept(view.host, state("{}"))
        val names = listOf(t("vibe.level_0"), t("vibe.level_1"), t("vibe.level_2"), t("vibe.level_3"))
        fun choose(project: Boolean, level: Int) =
            inspectVibePanel(320, 900, content = { view.TeamChoices(project, false) }) { nodes ->
                val choice = nodes.vibeControl("$level  ${names[level]}")
                assertEquals(Role.RadioButton, choice.config[SemanticsProperties.Role])
                assertTrue(choice.config[SemanticsActions.OnClick].action!!.invoke())
            }
        choose(project = false, level = 0)
        assertEquals(command("orchestrate", "level" to 0).toString(), client.requests.last())
        view.accept(view.host, state("{}"))
        choose(project = true, level = 2)
        assertEquals(command("collaborate", "level" to 2).toString(), client.requests.last())
        view.accept(view.host, state("{}"))
        choose(project = true, level = 3)
        assertEquals(command("collaborate", "level" to 3).toString(), client.requests.last())
        // Choosing the current level again must not send a request.
        view.accept(view.host, state("{}"))
        val sent = client.requests.size
        choose(project = false, level = 2)
        assertEquals(sent, client.requests.size)
    }
    @Test fun agentExchangesNameBothSidesAndExpandLongAnswers() {
        val view = VibeMemory()
        view.host = "lab"
        view.bind(client())
        view.accept(view.host, VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
            tasks = listOf(VibeTask(id = "job", kind = "work"))))
        view.go(VibeScreen.Chat)
        fun show(message: VibeMessage, check: (List<androidx.compose.ui.semantics.SemanticsNode>, List<String>) -> Unit) =
            inspectVibePanel(360, 600, content = { view.Exchange(message, message.exchange!!) }) { nodes ->
                check(nodes, nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text })
            }
        show(VibeMessage(1, "delegate", "Fix it", "Codex", task = "job", exchange = VibeExchange(peer = "Claude",
            role = "ux", done = "tests pass", depends = listOf("a")))) { nodes, texts ->
            assertTrue(texts.containsAll(listOf("Codex", "Claude", "ux", t("vibe.delegated"), "Fix it")))
            assertTrue("${t("vibe.criteria")}  tests pass" in texts && "${t("vibe.parents")}  a" in texts)
            assertTrue(nodes.vibeControl(t("vibe.open_task")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertEquals(VibeScreen.Tasks, view.screen)
        assertEquals("job", view.task)
        view.go(VibeScreen.Chat)
        val long = VibeMessage(2, "statement", "The whole statement", "Grok", task = "old",
            exchange = VibeExchange(role = "core", turn = 2, excerpt = "The whole"))
        show(long) { nodes, texts ->
            assertTrue(texts.containsAll(listOf("Grok Build", t("vibe.reply"), "The whole")))
            assertFalse("The whole statement" in texts || t("vibe.open_task") in texts)
            assertTrue(nodes.vibeControl(t("common.expand")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        show(long) { _, texts -> assertTrue("The whole statement" in texts && t("common.collapse") in texts) }
        show(VibeMessage(3, "discuss", "Tabs?", "Codex", exchange = VibeExchange(members = listOf(
            VibeMember("ux", "Claude"), VibeMember("core", "AGY"))))) { _, texts ->
            assertTrue(texts.containsAll(listOf(t("vibe.discussion"), "Tabs?", "ux", "Claude", "core", "AGY")))
        }
    }
    @Test fun firstMessageReceiptProtectsNewChoicesCompositionAndOtherPrompts() {
        val view = VibeMemory()
        view.host = "host"
        val state = VibeHostOverview(connected=true, installed=true, project="p", projects=listOf(VibeProject(id="p")))
        view.accept(view.host,state)
        view.chooseLevel(1)
        val key = view.key
        val initial = assertNotNull(view.initialOptions)
        assertEquals(setOf("orchestrate"), initial.keys)
        val composing = TextFieldValue("한", composition=androidx.compose.ui.text.TextRange(0,1))
        view.drafts[key] = composing
        view.pendingDrafts[view.host] = PendingDraft("first",key,"한",initial)
        view.accept(view.host,state.copy(ack="first",conversation="created"))
        view.accept(view.host,state)
        assertEquals(composing,view.drafts[key])
        assertEquals(initial,view.initialOptions)
        view.drafts[key] = TextFieldValue("draft")
        view.pendingDrafts[view.host] = PendingDraft("module",key,null,initial)
        view.accept(view.host,state.copy(ack="module",conversation="created"))
        view.accept(view.host,state)
        assertEquals("draft",view.drafts[key]?.text)
        assertEquals(initial,view.initialOptions)
        view.pendingDrafts[view.host] = PendingDraft("next",key,"draft",initial)
        view.chooseLevel(0)
        view.accept(view.host,state.copy(ack="next",conversation="created"))
        view.accept(view.host,state)
        assertEquals("draft",view.drafts[key]?.text)
        assertEquals(JsonPrimitive(0),view.initialOptions?.get("orchestrate"))
    }
    @Test fun conflictPreservesBufferAcrossProjectsAndDoesNotPersistContent() {
        val view=VibeMemory()
        val doc=VibeDocument(file="private.rs",text="base",revision="one",editable=true)
        val state=VibeHostOverview(project="p",conversation="c",detail=VibeDetail(document=doc))
        view.host="a"
        view.accept("a",state)
        val buffer=assertNotNull(view.current)
        assertFalse(buffer.editing)
        buffer.editing=true
        buffer.editor.change(TextFieldValue("secret"))
        view.accept("a",state.copy(project="two",detail=null))
        assertNull(view.current)
        view.accept("a",state.copy(detail=VibeDetail(document=doc.copy(text="external",revision="two"))))
        assertSame(buffer,view.current)
        assertEquals("external",buffer.latest?.text)
        assertEquals("secret",buffer.editor.value.text)
        assertTrue(view.dirty)
        val saved=Json.encodeToString(Preferences(vibeRecent=mapOf("a" to listOf(RecentProject("p","name")))))
        assertFalse(listOf("private.rs","external","secret").any { it in saved })
    }

    private val archiveState = VibeHostOverview(version = 5, connected = true, installed = true, project = "p", conversation = "c",
        projects = listOf(VibeProject("p", "Workspace", revision = 7, settings = vibeJson.parseToJsonElement("""{"main":{"model":"m"}}""")),
            VibeProject("other", "Dashboard", revision = 3, settings = vibeJson.parseToJsonElement("""{"autoArchiveDays":15}"""))),
        conversations = listOf(VibeConversation("c", "Open chat"), VibeConversation("old", "Put away", archived = 1)))

    private fun archiveView(client: WorkspaceTest.Connection = client(), state: VibeHostOverview = archiveState): VibeMemory {
        val view = VibeMemory()
        view.bind(client)
        view.host = client.host.id
        view.accept(view.host, state)
        view.go(VibeScreen.Chat)
        return view
    }

    private fun List<SemanticsNode>.pressDescribed(label: String) =
        assertTrue(single { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(label) == true }
            .config[SemanticsActions.OnClick].action!!.invoke())

    @Test fun projectNamesPreferOnlyTheirOwnFirstMessageOnPhonePanelAndPicker() = withIdeModel { model ->
        fun SemanticsNode.press() = assertTrue(config[SemanticsActions.OnClick].action!!.invoke())
        val first = TextFieldValue("첫 요청", TextRange(3, 1))
        for (entry in listOf("phone", "panel", "picker")) {
            val view = archiveView()
            view.tabs.resize(entry != "phone", view)
            val build = client("build")
            view.bind(build)
            view.accept("build", archiveState.copy(projects = listOf(VibeProject("p", "Library"))))
            view.drafts["lab:p:"] = TextFieldValue("another host")
            view.drafts["build:other:"] = TextFieldValue("another project")
            view.drafts["build:p:c"] = TextFieldValue("reply")
            fun selectName() {
                if (entry == "picker") {
                    driveVibePanel(960, 640, content = { view.ProjectPicker(model) }) {
                        nodes().vibeControl(assertNotNull(view.project).name).press()
                        render()
                        nodes().vibeControl("Library · build").press()
                    }
                } else {
                    if (entry == "phone") view.go(VibeScreen.Projects)
                    inspectVibePanel(if (entry == "phone") 320 else 240, 900, content = { view.ProjectList(model, {}) }) {
                        it.vibeControl("Library").press()
                    }
                }
                assertNull(view.popup)
            }
            view.drafts["build:p:"] = TextFieldValue(" \n\t")
            selectName()
            assertEquals(VibeTab(VibeScreen.Chat, "build", "p", null), view.requestedPage, entry)
            view.submitSelection()
            val state = view.overview.copy(busy = false, ack = "request-1")
            view.accept("build", state)
            assertEquals("reply", view.drafts[view.key]?.text, entry)
            view.drafts["build:p:"] = first
            selectName()
            assertEquals(VibeTab(VibeScreen.Chat, "build", "p", ""), view.requestedPage, entry)
            view.submitSelection()
            view.accept("build", state.copy(ack = "request-2", conversation = ""))
            assertTrue(view.canSubmit, entry)
            assertEquals(first, view.drafts[view.key], entry)
            if (entry == "phone") view.go(VibeScreen.Projects)
            inspectVibePanel(320, 900, content = { view.ProjectList(model, {}) }) {
                it.vibeControl("Open chat").press()
            }
            assertEquals(VibeTab(VibeScreen.Chat, "build", "p", "c"), view.requestedPage, entry)
            assertEquals(first, view.drafts["build:p:"])
        }
    }

    @Test fun firstMessagesNeverRedirectNotificationsLogsOrRestoredTabs() = withIdeModel { model ->
        val view = model.vibe
        val draft = TextFieldValue("waiting")
        view.drafts["lab:p:"] = draft
        val event = VibeEvent(seq = 3, project = "p", conversation = "log")
        view.accept("lab", archiveState.copy(homeEvents = listOf(event)))
        view.openHomeLog(view.homeLogRows().single())
        assertEquals(VibeTab(VibeScreen.Chat, "lab", "p", "log"), view.requestedPage)
        model.openVibeChat("lab", VibeChat("p", "notification"))
        assertEquals(VibeTab(VibeScreen.Chat, "lab", "p", "notification"), view.requestedPage)
        val tab = VibeTab(VibeScreen.Chat, "lab", "p", "tab")
        view.activatePage(tab)
        assertEquals(tab, view.requestedPage)
        assertEquals(draft, view.drafts["lab:p:"])
    }

    @Test fun completionTimesUseTheLocalYearAndStayEmptyWhenUnknown() {
        val seoul = java.time.ZoneId.of("Asia/Seoul")
        fun at(text: String) = java.time.LocalDateTime.parse(text).atZone(seoul).toInstant()
        val now = at("2027-01-01T00:05").toEpochMilli()
        fun shown(seconds: Double?, zone: java.time.ZoneId = seoul) = completedAt(seconds, now, zone, UiLanguage.English)
        val midnight = at("2027-01-01T00:00").epochSecond.toDouble()
        assertEquals("01.01" to "00:00", shown(midnight + 0.75)?.let { it.date to it.time })
        assertEquals("26.12.31" to "23:59", shown(midnight - 0.25)?.let { it.date to it.time })
        // On a device further west both the event and this moment still belong to the old year.
        assertEquals("12.31" to "15:00", shown(midnight, java.time.ZoneId.of("UTC"))?.let { it.date to it.time })
        for (part in listOf("2027", "January", "1")) assertContains(assertNotNull(shown(midnight)).full, part)
        for (unknown in listOf(null, 0.0, -1.0, Double.NaN, Double.POSITIVE_INFINITY)) assertNull(shown(unknown))
    }

    @Test fun chatMarksShareOneBoxAndRunningAndDoneHaveTheSameDiameter() {
        assertEquals(ChatMark.entries.toSet(), listOf("running", "done", "waiting", "queued", "failed", "stopped", "stopping")
            .mapNotNull { chatMark(it, true) }.toSet())
        assertEquals(listOf(ChatMark.Done, ChatMark.Failed, ChatMark.Stopped),
            listOf("running", "waiting", "stopping", "done", "failed", "stopped").mapNotNull { chatMark(it, false) })
        assertNull(chatMark(null, true))
        val drawn = mutableMapOf<ChatMark, List<Float>>()
        for (mark in ChatMark.entries) driveVibePanel(30, 30, content = {
            androidx.compose.foundation.layout.Box(androidx.compose.ui.Modifier.padding(10.dp)) { ChatMarkShape(mark) }
        }) {
            val node = parts().single { it.config.contains(SemanticsProperties.ContentDescription) }
            assertEquals(listOf(t(mark.label)), node.config[SemanticsProperties.ContentDescription])
            assertEquals(androidx.compose.ui.geometry.Rect(10f, 10f, 20f, 20f), node.boundsInRoot)
            val pixels = image.toPixelMap()
            drawn[mark] = (0 until 30).flatMap { y -> (0 until 30).map { x -> pixels[x, y].alpha } }
        }
        fun List<Float>.columns() = indices.filter { this[it] > 0.1f }.map { it % 30 }
        fun List<Float>.rows() = indices.filter { this[it] > 0.1f }.map { it / 30 }
        for (mark in listOf(ChatMark.Running, ChatMark.Done)) {
            val pixels = drawn.getValue(mark)
            assertEquals(listOf(10, 19, 10, 19), listOf(pixels.columns().min(), pixels.columns().max(),
                pixels.rows().min(), pixels.rows().max()), mark.name)
        }
        val center = 15 * 30 + 15
        assertEquals(1f, drawn.getValue(ChatMark.Running)[center])
        assertEquals(0f, drawn.getValue(ChatMark.Done)[center])
        // Without color every state still looks different.
        assertEquals(ChatMark.entries.size, drawn.values.toSet().size)
    }

    @Test fun waitingFailureAndStopUseDistinctThemeColorsAndShapes() {
        for (scheme in listOf(lightColorScheme(), darkColorScheme())) {
            var caution = 0
            driveVibePanel(10, 30, content = {
                MaterialTheme(colorScheme = scheme) {
                    caution = issueColor(IssueSeverity.Caution).toArgb()
                    Column {
                        ChatMarkShape(ChatMark.Waiting)
                        ChatMarkShape(ChatMark.Failed)
                        ChatMarkShape(ChatMark.Stopped)
                    }
                }
            }) {
                val pixels = image.toPixelMap()
                assertEquals(caution, pixels[5, 5].toArgb())
                assertNotEquals(scheme.primary.toArgb(), caution)
                // Sample each stroke away from the crossing, where antialiasing can round a channel by one.
                assertEquals(scheme.error.toArgb(), pixels[3, 13].toArgb())
                assertEquals(scheme.error.toArgb(), pixels[3, 16].toArgb())
                assertEquals(1f, pixels[5, 15].alpha)
                assertEquals(scheme.onSurfaceVariant.toArgb(), pixels[5, 25].toArgb())
                // A diamond reaches each side, an X its corners, a square both.
                assertTrue(pixels[1, 5].alpha > 0.9f && pixels[1, 1].alpha == 0f)
                assertTrue(pixels[1, 15].alpha == 0f && pixels[1, 11].alpha > 0.9f)
                assertTrue(pixels[2, 25].alpha > 0.9f && pixels[2, 22].alpha > 0.9f)
            }
        }
    }

    private fun SemanticsNode.textLayout(): TextLayoutResult {
        val results = mutableListOf<TextLayoutResult>()
        assertTrue(config[SemanticsActions.GetTextLayoutResult].action!!.invoke(results))
        return results.single()
    }

    @Test fun projectRowsKeepTitlesTimesAndMenusApartAndLeaveArchivedChatsOut() = withIdeModel { model ->
        val long = "Reconnect after a very long sleep ".repeat(8)
        val old = 1_700_000_000.25
        val zone = java.time.ZoneId.systemDefault()
        val recent = java.time.ZonedDateTime.now(zone).toEpochSecond().toDouble()
        val state = archiveState.copy(status = "running", conversations = listOf(
            VibeConversation("c", long, status = "running", lastCompletedAt = old),
            VibeConversation("d", "Failed later", status = "failed", lastCompletedAt = recent),
            VibeConversation("e", "Never answered", status = "stopped"), archiveState.conversations.last()))
        for ((width, scale, wide) in listOf(Triple(320, 1f, false), Triple(320, 2f, false), Triple(390, 1f, false),
            Triple(600, 1.3f, false), Triple(184, 1f, true), Triple(184, 2f, true), Triple(300, 1f, true))) {
            val view = archiveView(state = state)
            view.drafts["lab:p:c"] = TextFieldValue("unsent")
            view.drafts["lab:p:"] = TextFieldValue("first message")
            view.tabs.resize(wide, view)
            driveVibePanel(width, 900, scale, { view.ProjectList(model, {}) }) {
                val size = "$width ($scale)"
                assertTrue(nodes().withText("Put away").isEmpty(), size)
                val row = nodes().vibeControl(long)
                assertTrue(row.boundsInRoot.height >= 48 && row.boundsInRoot.right <= width, size)
                assertTrue(row.config[SemanticsProperties.Text].any { it.text == t("vibe.draft") })
                val titleNode = parts().withText(long).single()
                val title = titleNode.boundsInRoot
                val layout = titleNode.textLayout()
                assertEquals(TextOverflow.Ellipsis, layout.layoutInput.overflow, size)
                assertEquals(1, layout.lineCount, size)
                assertTrue(layout.hasVisualOverflow, size)
                val at = assertNotNull(completedAt(old))
                val spoken = parts().filter { it.config.getOrNull(SemanticsProperties.ContentDescription)
                    ?.contains(tr("vibe.last_completed", at.full)) == true }.first { it.boundsInRoot.top >= row.boundsInRoot.top }
                val time = spoken.boundsInRoot
                assertTrue(title.width >= 40 && title.right <= time.left && time.right <= width, "$size $title $time")
                assertTrue(time.top >= row.boundsInRoot.top && time.bottom <= row.boundsInRoot.bottom, "$size $time")
                assertEquals(width < 360 * scale, time.height > 14 * scale * 1.5f, "$size $time")
                val lines = if (width < 360 * scale) listOf(at.date, at.time) else listOf("${at.date} ${at.time}")
                for (line in lines) {
                    val node = parts().withText(line).first { it.boundsInRoot.overlaps(time) }
                    val stamp = node.textLayout()
                    assertEquals(11.sp, stamp.layoutInput.style.fontSize)
                    assertEquals(1, stamp.lineCount)
                    assertEquals(TextOverflow.Visible, stamp.layoutInput.overflow)
                    assertTrue(node.boundsInRoot.left + stamp.getLineRight(0) <= width,
                        "$size $line ${stamp.getLineRight(0)} ${node.boundsInRoot}")
                }
                val other = nodes().vibeControl("Failed later").boundsInRoot
                assertTrue(nodes().described(tr("vibe.last_completed", assertNotNull(completedAt(recent)).full))
                    .any { it.boundsInRoot.overlaps(other) }, size)
                assertTrue(nodes().vibeControl("Never answered").config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
                    .none { t("vibe.last_completed").substringBefore('{') in it })
                for (name in listOf("Workspace", "Dashboard")) {
                    val header = nodes().vibeControl(name).boundsInRoot
                    val menu = nodes().described("${t("vibe.project_actions")} · $name · lab").single().boundsInRoot
                    assertTrue(menu.width >= 48 && menu.height >= 48 && menu.right <= width && header.width >= 48, "$size $menu")
                    assertTrue(header.right <= menu.left && menu.center.y in header.top..header.bottom, "$size $header $menu")
                    if (!wide) {
                        val start = nodes().described("${t("vibe.new")} · $name · lab").single().boundsInRoot
                        assertTrue(start.width >= 48 && start.height >= 48 && start.left >= header.right && start.right <= menu.left,
                            "$size $start")
                    }
                }
            }
        }
    }

    @Test fun archivedListsStayWithTheirProjectAndNeverTouchTheOpenChat() = withIdeModel { model ->
        val lab = client()
        val build = client("build")
        val doc = VibeDocument(file = "draft.kt", text = "base", revision = "1", editable = true)
        val view = archiveView(lab, archiveState.copy(detail = VibeDetail(document = doc)))
        val buffer = assertNotNull(view.current)
        buffer.editing = true
        buffer.editor.change(TextFieldValue("working copy", TextRange(3)))
        view.attachTerminal(view.scope, lab)
        view.bind(build)
        // The same project ID exists on both hosts.
        view.accept("build", archiveState.copy(conversation = ""))
        view.drafts["build:other:"] = TextFieldValue("new message")
        val draft = TextFieldValue("unsent", TextRange(1, 4))
        view.editDraft(view.key, draft)
        view.dockedTerminal = true
        view.go(VibeScreen.Projects)
        inspectVibePanel(390, 800, content = { view.ProjectList(model, {}) }) {
            it.pressDescribed("${t("vibe.project_actions")} · Workspace · lab")
        }
        val before = view.overview
        view.showProjectSheet(ArchiveSheet("build", "other", "Dashboard"))
        assertTrue(!view.terminalVisible && view.readableChats(true, null, open = true).isEmpty())
        view.advanceProjectSheet()
        assertEquals(command("archivedChats", "project" to "other").toString(), build.requests.single())
        // The same poll must not ask twice, and a busy or replaced answer is not this list.
        view.advanceProjectSheet()
        assertEquals(1, build.requests.size)
        val page = view.sheet as ArchiveSheet
        val old = VibeConversation("past", "Release notes", archived = 1, status = "done", lastCompletedAt = 1_700_000_000.0)
        fun answer(id: String, project: String = "other", version: Long, loading: Boolean = false) = archiveState.copy(
            version = version, conversation = "", archivedChats = VibeArchivedChats(id, project, loading, conversations = listOf(old)))
        // A matching receipt and project on a different host cannot supply the page.
        view.accept("lab", before.copy(archivedChats = answer("request-1", version = 6).archivedChats))
        assertNull(page.page(view))
        view.accept("lab", before)
        view.accept("build", answer("request-1", version = 6, loading = true))
        assertTrue(assertNotNull(page.page(view)).loading)
        view.openArchived(page, old)
        assertSame(page, view.sheet)
        for (wrong in listOf(answer("request-1", project = "p", version = 7), answer("late", version = 7),
            answer("request-1", version = 7).copy(projects = emptyList()))) {
            view.accept("build", wrong)
            assertNull(page.page(view))
        }
        view.accept("build", archiveState.copy(version = 8, conversation = ""))
        view.advanceProjectSheet()
        assertEquals(2, build.requests.size)
        val reply = answer("request-2", version = 9)
        val rows = assertNotNull(reply.archivedChats)
        view.accept("build", reply.copy(archivedChats = rows.copy(failed = true)))
        view.openArchived(page, old)
        assertSame(page, view.sheet)
        val blank = old.copy(id = "", name = "Invalid")
        view.accept("build", reply.copy(archivedChats = rows.copy(conversations = listOf(
            old, old, blank, archiveState.conversations.first()))))
        view.openArchived(page, blank)
        assertSame(page, view.sheet)
        view.advanceProjectSheet()
        assertEquals(2, build.requests.size)
        // Rotating keeps the page. Nothing of the open chat has changed or been requested.
        for ((width, height) in listOf(320 to 640, 740 to 360, 1200 to 740))
            inspectVibePanel(width, height, content = { view.Ide(model, {}, {}, {}) }) { nodes ->
                val row = nodes.vibeControl(old.name).boundsInRoot
                assertTrue(nodes.withText("Invalid").isEmpty() && nodes.withText("Open chat").isEmpty())
                assertTrue(row.height >= 48 && row.right <= width && row.bottom <= height, "$width x $height $row")
                assertNotNull(nodes.described(t("common.close")).single())
            }
        assertSame(page, view.sheet)
        assertEquals(before, view.overview)
        assertSame(lab, view.currentTerminal(listOf(lab, build)))
        assertSame(buffer, view.current)
        assertEquals(TextFieldValue("working copy", TextRange(3)), buffer.editor.value)
        assertEquals("lab" to VibeScreen.Chat, view.host to view.screen)
        assertEquals(draft, view.drafts[view.key])
        assertTrue(view.pending == null && lab.requests.isEmpty())
        val firstRead = page.read
        build.generation++
        assertNull(page.page(view))
        view.openArchived(page, old)
        assertSame(page, view.sheet)
        view.unbind("build")
        assertNull(page.receipt)
        view.openArchived(page, old)
        assertSame(page, view.sheet)
        view.bind(build)
        view.accept("build", archiveState.copy(version = 1, conversation = ""))
        view.advanceProjectSheet()
        view.accept("build", answer("request-3", version = 2))
        view.openArchived(page, old, firstRead)
        assertSame(page, view.sheet)
        assertNull(view.pending)
        driveVibePanel(320, 640, 2f, content = { view.ProjectSheetDialog(page, 640.dp) }) {
            val completed = assertNotNull(completedAt(old.lastCompletedAt))
            val label = tr("vibe.last_completed", completed.full)
            val title = parts().withText(old.name).single().boundsInRoot
            val stamp = parts().described(label).single().boundsInRoot
            assertTrue(title.right <= stamp.left && stamp.right <= 320 && stamp.height > 42, "$title · $stamp")
            for (line in listOf(completed.date, completed.time)) {
                val node = parts().withText(line).single()
                assertEquals(11.sp, node.textLayout().layoutInput.style.fontSize)
                assertEquals(stamp.right, node.boundsInRoot.right)
            }
            assertTrue(nodes().vibeControl(old.name).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertNull(view.sheet)
        assertEquals("build", view.host)
        assertEquals(command("snapshot", "project" to "other", "conversation" to "past", "latest" to false), view.pending)
        assertEquals(draft, view.drafts["lab:p:c"])
    }

    @Test fun archivedChatsKeepTheirDraftButOfferOnlyToResume() {
        val client = client()
        val question = VibeApproval("q", kind = "plan", body = "plan", revision = 2)
        val open = archiveState.copy(status = "failed", run = "r", approvals = listOf(question))
        val view = archiveView(client, open)
        val composing = TextFieldValue("한그", TextRange(2), TextRange(1, 2))
        view.editDraft(view.key, composing)
        view.expandDraft(view.key)
        assertTrue(view.draftExpanded)
        // The host may put the chat away while its next message is being typed.
        val away = open.copy(version = 6, conversations = listOf(VibeConversation("c", "Open chat", archived = 1, revision = 4)))
        view.accept(view.host, away)
        assertTrue(view.archived && view.canSubmit && !view.canSend)
        assertFalse(view.draftExpanded)
        view.expandDraft(view.key)
        assertFalse(view.draftExpanded)
        assertFalse(view.startReference())
        assertFalse(view.attach("late editor action"))
        view.planning = true
        assertFalse(view.planning)
        assertEquals(composing, view.drafts[view.key])
        val draft = TextFieldValue("한글", TextRange(2))
        view.editDraft(view.key, draft)
        view.send()
        assertTrue(view.draftEnter(view.key, Key.Enter, enterSends = true))
        assertTrue(view.draftEnter(view.key, Key.Enter, enterSends = false, shortcut = true))
        assertTrue(view.draftEnter(view.key, Key.NumPadEnter, enterSends = false, shift = true))
        view.inputDraft(view.key, draft.insertDraft("\n"), enterSends = true)
        view.inputDraft(view.key, TextFieldValue("late paste"), enterSends = false)
        for (request in listOf(command("send", "text" to "x", "target" to "module"), command("restart", "run" to "r"),
            command("decide", "approval" to "q", "revision" to 2, "answer" to true), command("revise", "approval" to "q", "revision" to 2),
            command("model", "picker" to "task:t"), command("model", "picker" to "chat"),
            command("orchestrate", "level" to 2), command("aside"), command("assign"))) assertNull(view.submit(request))
        assertNull(view.overview.restartRequest())
        assertTrue(client.requests.isEmpty() && view.pendingDrafts.isEmpty())
        assertEquals(composing, view.drafts[view.key])
        for ((width, height, scale) in listOf(Triple(320, 640, 1f), Triple(320, 640, 2f), Triple(640, 180, 1f), Triple(840, 480, 1f)))
            inspectVibePanel(width, height, scale, { view.Conversation(true) {} }) { nodes ->
                val size = "$width x $height ($scale)"
                val resume = nodes.vibeControl(t("vibe.resume"))
                val send = nodes.vibeControl(t("vibe.send"))
                assertTrue(send.config.contains(SemanticsProperties.Disabled) && !resume.config.contains(SemanticsProperties.Disabled), size)
                for (bounds in listOf(resume, send).map { it.boundsInRoot })
                    assertTrue(bounds.width >= 48 && bounds.height >= 48 && bounds.right <= width && bounds.bottom <= height, "$size $bounds")
                assertFalse(resume.boundsInRoot.overlaps(send.boundsInRoot))
                assertTrue(nodes.none { it.config.contains(SemanticsActions.SetText) })
                assertTrue(nodes.described(t("vibe.expand_draft")).isEmpty())
                assertTrue(nodes.withText(t("vibe.restart")).isEmpty())
                assertTrue(nodes.withText(t("vibe.approve")).all { it.config.contains(SemanticsProperties.Disabled) })
            }
        inspectVibePanel(320, 640, content = { view.Conversation(true) {} }) {
            assertTrue(it.vibeControl(t("vibe.resume")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertEquals(command("archive").toString(), client.requests.single())
        assertFalse(view.canSubmit)
        view.accept(view.host, open.copy(version = 7, ack = "request-1"))
        assertTrue(view.canSend)
        assertEquals(composing, view.drafts[view.key])
        assertFalse(view.draftExpanded)
        view.editDraft(view.key, draft)
        view.send()
        assertEquals(2, client.requests.size)

        // An unrelated reply must not enable Send or cause a second toggle.
        val other = client()
        val stale = archiveView(other, open)
        val reference = TextFieldValue("@src", TextRange(4))
        stale.editDraft(stale.key, reference)
        assertNotNull(stale.reference)
        stale.accept(stale.host, away)
        assertNull(stale.reference)
        assertFalse(stale.startReference())
        assertFalse(stale.attach("new text"))
        stale.submit(command("archive"))
        stale.accept(stale.host, open.copy(version = 7, ack = "late"))
        assertFalse(stale.canSend)
        assertTrue(stale.selectionRejected)
        assertEquals(reference, stale.drafts[stale.key])
        assertEquals(1, other.requests.size)
    }

    private fun VibeMemory.chooseProjectAction(model: AppModel, label: String, action: String) {
        driveVibePanel(320, 900, content = { ProjectList(model, {}) }) {
            nodes().pressDescribed("${t("vibe.project_actions")} · $label")
            render()
            assertTrue(nodes().vibeControl(t(action)).config[SemanticsActions.OnClick].action!!.invoke())
        }
    }

    @Test fun projectMenuRenamesOnlyTheReviewedProjectOnItsOwnHost() = withIdeModel { model ->
        val lab = client()
        val build = client("build")
        val view = archiveView(lab)
        view.bind(build)
        view.accept("build", archiveState)
        view.go(VibeScreen.Projects)
        val draft = TextFieldValue("stay here")
        view.drafts[view.key] = draft
        fun rename(): RenameProjectSheet {
            view.chooseProjectAction(model, "Dashboard · build", "vibe.rename")
            return assertIs<RenameProjectSheet>(view.sheet)
        }
        val cancelled = rename()
        driveVibePanel(320, 640, 1.5f, { view.ProjectSheetDialog(cancelled, 640.dp) }) {
            assertEquals("Dashboard", field().config[SemanticsProperties.EditableText].text)
            assertTrue(nodes().vibeControl(t("common.cancel")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertNull(view.sheet)
        assertEquals(VibeScreen.Projects, view.popup)
        val page = rename()
        for (invalid in listOf("  ", "two\nlines", "a".repeat(121))) {
            page.input = TextFieldValue(invalid)
            assertFalse(page.valid)
            view.saveProjectEdit(page)
        }
        page.input = TextFieldValue("  이름 수정  ")
        val changed = archiveState.copy(projects = archiveState.projects.map { it.copy(revision = it.revision + 1) })
        view.accept("build", changed)
        view.saveProjectEdit(page)
        assertEquals(t("vibe.stale"), page.error)
        assertNull(view.pending)
        assertEquals("lab:p:c", view.key)
        assertTrue(build.requests.isEmpty())
        view.saveProjectEdit(page)
        assertEquals(VibeTab(VibeScreen.Chat, "build", "other", null), view.requestedPage)
        view.submitSelection()
        val opened = changed.copy(project = "other", conversation = "", version = 6, ack = "request-1")
        view.accept("build", opened)
        view.advanceProjectSheet()
        assertEquals(command("renameProject", "text" to "이름 수정").toString(), build.requests.last())
        assertEquals(2, build.requests.size)
        view.accept("build", opened.copy(ack = "request-2", version = 7, projects = opened.projects.map {
            if (it.id == "other") it.copy(name = "이름 수정", revision = it.revision + 1) else it
        }))
        view.advanceProjectSheet()
        assertNull(view.sheet)
        assertEquals("이름 수정", view.project?.name)
        assertEquals(draft, view.drafts["lab:p:c"])
        assertTrue(lab.requests.isEmpty())
    }

    @Test fun projectHostAndSelectedHostHeadingsStandOutInBothThemes() = withIdeModel { model ->
        val lab = client()
        val view = archiveView(lab)
        model.local.value = LocalState(hosts = listOf(lab.host))
        view.go(VibeScreen.Projects)
        for (theme in listOf(lightColorScheme(), darkColorScheme())) {
            driveVibePanel(320, 1000, content = { MaterialTheme(colorScheme = theme) { view.ProjectList(model, {}) } }) {
                val headers = nodes().filter { it.config.contains(SemanticsProperties.Heading) }
                val sections = listOf(t("vibe.projects"), t("common.hosts"), tr("vibe.selected_host", "lab"))
                    .map { headers.withText(it).single().boundsInRoot }
                assertTrue(sections.zipWithNext().all { (before, after) -> before.bottom < after.top })
                val pixels = image.toPixelMap()
                val row = nodes().vibeControl("Dashboard").boundsInRoot
                for (section in sections)
                    assertNotEquals(pixels[2, row.center.y.toInt()], pixels[2, section.center.y.toInt()])
            }
        }
    }

    @Test fun removedProjectsStayOffDeviceListsUntilRestoredEvenAfterReconnect() = withIdeModel { model ->
        val lab = client()
        val build = client("build")
        val view = archiveView(lab)
        view.bind(build)
        view.accept("build", archiveState)
        val recent = listOf(RecentProject("p", "Workspace"))
        model.local.value = LocalState(hosts = listOf(lab.host, build.host),
            preferences = Preferences(vibeRecent = mapOf("lab" to recent, "build" to recent)))
        view.go(VibeScreen.Projects)
        val list: @Composable () -> Unit = { view.ProjectList(model, {}) }
        val label = "Workspace · lab"
        fun remove(): VibePrompt {
            view.chooseProjectAction(model, label, "vibe.remove_from_list")
            return assertNotNull(view.prompt).also { view.prompt = null }
        }
        assertTrue(label in remove().context)
        assertTrue(model.local.value.preferences.vibeHiddenProjects.isEmpty())
        remove().confirm("")
        model.local.value = model.repository.read()
        assertTrue(model.local.value.preferences.projectHidden("lab", "p"))
        assertFalse(model.local.value.preferences.projectHidden("build", "p"))
        assertEquals("lab:p:c", view.key)
        assertTrue(lab.requests.isEmpty() && build.requests.isEmpty())
        view.unbind("lab")
        view.bind(lab)
        view.accept("lab", archiveState.copy(version = 9))
        view.submitSelection()
        view.accept("lab", archiveState.copy(version = 10, ack = "request-1"))
        assertFalse(view.loadingPage)
        assertEquals("snapshot", vibeJson.parseToJsonElement(lab.requests.single()).str("op"))
        inspectVibePanel(320, 900, content = list) {
            assertTrue(it.described(label).isEmpty())
            assertTrue(it.described("Workspace · build").isNotEmpty())
        }
        view.closePopup()
        view.tabs.resize(true, view)
        driveVibePanel(960, 640, content = { view.ProjectPicker(model) }) {
            assertTrue(nodes().vibeControl("Workspace").config[SemanticsActions.OnClick].action!!.invoke())
            render()
            assertTrue(nodes().withText(label).isEmpty())
            assertTrue(nodes().withText("Workspace · build").isNotEmpty())
        }
        view.tabs.resize(false, view)
        view.go(VibeScreen.Projects)
        driveVibePanel(320, 900, content = list) {
            assertTrue(nodes().vibeControl(tr("vibe.hidden_projects", 1)).config[SemanticsActions.OnClick].action!!.invoke())
            render()
            nodes().pressDescribed("${t("vibe.show_project")} · $label")
            render()
            assertTrue(nodes().described(label).isNotEmpty())
        }
        assertTrue(model.repository.read().preferences.vibeHiddenProjects.isEmpty())
        assertEquals(recent, model.local.value.preferences.vibeRecent["lab"])
    }

    @Test fun cancellingAnotherProjectsMenuOrSavingStaleSettingsKeepsTheActiveChat() = withIdeModel { model ->
        val lab = client()
        val build = client("build")
        val view = archiveView(lab)
        view.tabs.resize(true, view)
        val tab = view.tabs.selected
        view.bind(build)
        view.accept("build", archiveState)
        val draft = TextFieldValue("do not move", TextRange(2, 4))
        view.editDraft(view.key, draft)
        fun menu(action: String) = view.chooseProjectAction(model, "Dashboard · build", action)
        fun unchanged() {
            assertEquals("lab:p:c", view.key)
            assertEquals(tab, view.tabs.selected)
            assertEquals(draft, view.drafts[view.key])
            assertNull(view.pending)
            assertTrue(lab.requests.isEmpty())
        }
        menu("vibe.archived_chats")
        val list = assertIs<ArchiveSheet>(view.sheet)
        view.advanceProjectSheet()
        inspectVibePanel(320, 640, content = { view.ProjectSheetDialog(list, 640.dp) }) {
            it.pressDescribed(t("common.close"))
        }
        assertNull(view.sheet)
        unchanged()
        menu("vibe.auto_archive")
        val cancelled = assertIs<AutoArchiveSheet>(view.sheet)
        cancelled.turn(false)
        inspectVibePanel(320, 640, content = { view.ProjectSheetDialog(cancelled, 640.dp) }) {
            assertTrue(it.vibeControl(t("common.cancel")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertNull(view.sheet)
        view.saveProjectEdit(cancelled)
        unchanged()
        menu("vibe.auto_archive")
        val page = assertIs<AutoArchiveSheet>(view.sheet)
        page.choice = 1
        view.accept("build", archiveState.copy(projects = archiveState.projects.map { it.copy(revision = 9) }))
        view.saveProjectEdit(page)
        assertEquals(t("vibe.stale"), page.error)
        unchanged()
        build.generation++
        view.saveProjectEdit(page)
        assertFalse(page.saving)
        unchanged()
        assertEquals(listOf(command("archivedChats", "project" to "other").toString()), build.requests)
    }

    @Test fun autoArchiveStartsOffAndSavesOnlyTheCheckedProjectAndRevision() = withIdeModel { model ->
        val client = client()
        val view = archiveView(client)
        fun sheet() = view.sheet as AutoArchiveSheet
        view.showProjectSheet(AutoArchiveSheet("lab", "p", "Workspace"))
        assertEquals(0, sheet().days)
        inspectVibePanel(320, 640, 2f, { view.ProjectSheetDialog(sheet(), 640.dp) }) { nodes ->
            nodes.single { it.config.getOrNull(SemanticsProperties.Role) == Role.Switch }.let {
                assertEquals(ToggleableState.Off, it.config[SemanticsProperties.ToggleableState])
                assertTrue(it.config[SemanticsActions.OnClick].action!!.invoke())
            }
        }
        assertEquals(DefaultArchiveDays, sheet().days)
        for ((days, label) in listOf(1 to "settings.decrease", 15 to "settings.increase")) {
            sheet().choice = days
            inspectVibePanel(320, 640, 2f, { view.ProjectSheetDialog(sheet(), 640.dp) }) { nodes ->
                val step = nodes.described(t(label)).single()
                assertTrue(step.config.contains(SemanticsProperties.Disabled) && step.boundsInRoot.width >= 48)
                for (button in listOf("common.save", "common.cancel"))
                    assertTrue(nodes.vibeControl(t(button)).boundsInRoot.let { it.height >= 48 && it.bottom <= 640 && it.right <= 320 })
            }
        }
        sheet().choice = 7
        view.saveProjectEdit(sheet())
        view.advanceProjectSheet()
        assertEquals(listOf(command("autoArchive", "days" to 7).toString()), client.requests)
        view.accept("lab", archiveState.copy(version = 6, ack = "request-1", error = "changed elsewhere"))
        view.advanceProjectSheet()
        assertEquals("changed elsewhere", sheet().error)
        view.saveProjectEdit(sheet())
        view.advanceProjectSheet()
        val saved = archiveState.projects.map {
            if (it.id == "p") it.copy(revision = 8, settings = buildJsonObject { put("autoArchiveDays", 7) }) else it
        }
        view.accept("lab", archiveState.copy(version = 7, ack = "request-2", projects = saved))
        view.advanceProjectSheet()
        assertNull(view.sheet)

        // Looking at another project changes nothing. Saving opens it first and checks what was shown.
        client.requests.clear()
        view.drafts["lab:other:"] = TextFieldValue("do not choose this")
        view.showProjectSheet(AutoArchiveSheet("lab", "other", "Dashboard"))
        assertEquals(15, sheet().days)
        sheet().choice = 3
        assertNull(view.pending)
        view.saveProjectEdit(sheet())
        assertEquals(VibeTab(VibeScreen.Chat, "lab", "other", null), view.requestedPage)
        view.advanceProjectSheet()
        assertTrue(client.requests.isEmpty())
        view.submitSelection()
        val opened = archiveState.copy(version = 8, project = "other", conversation = "o", ack = "request-1")
        val changed = opened.copy(projects = opened.projects.map { if (it.id == "other") it.copy(revision = 4) else it })
        view.accept("lab", changed)
        view.advanceProjectSheet()
        assertEquals(1, client.requests.size)
        assertEquals(t("vibe.stale"), sheet().error)
        assertEquals(3, sheet().days)
        view.saveProjectEdit(sheet())
        view.advanceProjectSheet()
        assertEquals(command("autoArchive", "days" to 3).toString(), client.requests.last())
        view.unbind("lab")
        assertEquals(t("vibe.uncertain"), sheet().error)
        // A connection that comes back never repeats the change by itself.
        view.bind(client)
        view.accept("lab", changed.copy(version = 1))
        view.advanceProjectSheet()
        assertEquals(2, client.requests.size)
    }

    @Test fun draftMarksFollowHostAndProjectThroughFailureAndLaterTyping() = withIdeModel { model ->
        val client = client()
        val view = archiveView(client, archiveState.copy(conversation = ""))
        view.bind(client("build"))
        view.accept("build", archiveState)
        val key = view.key
        fun marks(project: String, host: String): List<Boolean> {
            var result = emptyList<Boolean>()
            inspectVibePanel(390, 1200, content = { view.ProjectList(model, {}) }) { nodes ->
                result = listOf("$project · $host", "${t("vibe.new")} · $project · $host").map { label ->
                    nodes.single { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(label) == true }
                        .config.getOrNull(SemanticsProperties.StateDescription) == t("vibe.draft")
                }
            }
            return result
        }
        view.editDraft(key, TextFieldValue("first", TextRange(5)))
        view.planning = true
        assertEquals(listOf(false, true), marks("Workspace", "lab"))
        assertEquals(listOf(false, false), marks("Workspace", "build"))
        view.send()
        view.accept("lab", archiveState.copy(version = 6, conversation = "", error = "refused"))
        assertEquals("first", view.drafts[key]?.text)
        view.send()
        view.editDraft(key, TextFieldValue("first and more", TextRange(14)))
        view.accept("lab", archiveState.copy(version = 7, conversation = "created", ack = "request-2"))
        assertNull(view.drafts[view.key])
        assertEquals("first and more", view.drafts[key]?.text)
        assertEquals(listOf(false, true), marks("Workspace", "lab"))
        // Folded, the project still says that something is waiting in it.
        view.accept("lab", archiveState.copy(version = 8, project = "other", conversation = "o"))
        assertEquals(listOf(true, true), marks("Workspace", "lab"))
        assertEquals(listOf(false, false), marks("Dashboard", "lab"))
        view.accept("lab", archiveState.copy(version = 9, conversation = ""))
        assertTrue(view.planning)
        // Even retyping the identical text after pressing Send is a new draft.
        view.send()
        view.editDraft(key, TextFieldValue(""))
        view.editDraft(key, TextFieldValue("first and more", TextRange(2, 5)))
        view.accept("lab", archiveState.copy(version = 10, conversation = "second", ack = "request-3"))
        view.accept("lab", archiveState.copy(version = 11, conversation = ""))
        assertEquals(TextRange(2, 5), view.drafts[key]?.selection)
        assertTrue(view.planning)
        view.editDraft(key, TextFieldValue(""))
        assertEquals(listOf(false, false), marks("Workspace", "lab"))
    }

    @Test fun firstSendKeepsTheWholeDraftAfterOptionOnlyEditsAndRetyping() {
        val state = archiveState.copy(conversation = "")
        val field = TextFieldValue("한글", TextRange(2), TextRange(1, 2))
        fun profile(model: String, effort: String) = buildJsonObject {
            put("agent", "Codex"); put("model", model); put("effort", effort)
        }
        for (change in listOf("model", "effort", "level", "plan", "toggleBack", "retype", "finish")) {
            val view = archiveView(state = state)
            val key = view.key
            view.picker = "chat"
            view.chooseProfile(profile("original", "high"))
            view.chooseLevel(2)
            view.planning = true
            view.editDraft(key, field)
            view.send()
            val sent = view.pendingDrafts.getValue("lab")
            view.editDraft(key, field.copy(composition = null))
            when (change) {
                "model" -> view.chooseProfile(profile("new", "high"))
                "effort" -> view.chooseProfile(profile("original", "low"))
                "level" -> view.chooseLevel(1)
                "plan" -> view.planning = false
                "toggleBack" -> { view.planning = false; view.planning = true }
                "retype" -> { view.editDraft(key, TextFieldValue()); view.editDraft(key, field.copy(composition = null)) }
            }
            val before = view.savedDrafts()
            view.accept("lab", state.copy(ack = sent.id, conversation = "made"))
            view.accept("lab", state)
            if (change == "finish") {
                assertNull(view.drafts[key])
                assertNull(view.initialOptions)
                assertFalse(view.planning)
            } else {
                assertEquals(before, view.savedDrafts(), change)
                assertEquals(field.copy(composition = null), view.drafts[key], change)
            }
        }
    }

    @Test fun firstSendNeedsItsOwnHostProjectAndSuccessfulCreationReceipt() {
        val state = archiveState.copy(conversation = "")
        val made = state.copy(ack = "request-1", conversation = "made")
        for (reply in listOf(made.copy(ack = "old"), made.copy(project = "other"), made.copy(conversation = ""),
            made.copy(error = "refused"), made.copy(connected = false), made.copy(installed = false))) {
            val view = archiveView(state = state)
            view.editDraft(view.key, TextFieldValue("first"))
            view.planning = true
            val before = view.savedDrafts()
            view.send()
            view.accept("other", made)
            assertEquals(before, view.savedDrafts())
            view.accept("lab", reply)
            assertEquals(before, view.savedDrafts())
        }
    }
}
