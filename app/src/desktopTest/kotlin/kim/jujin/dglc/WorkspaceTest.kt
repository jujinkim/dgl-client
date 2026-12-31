package kim.jujin.dglc

import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.*
import kim.jujin.dglc.ui.*
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.*
import java.nio.file.Files
import kotlin.test.*

class WorkspaceTest {
    @Test fun emptyManualWorkspaceKeepsModeAndSettingsInTheDesktopCorners() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("lab", "Lab", "example.test", username = "me")
            checkClippedManualRail(model)
            checkManualRail(model)
            for ((width, height) in listOf(320 to 640, 844 to 390, 840 to 600, 1200 to 800)) {
                model.modify { it.copy(hosts = listOf(host), preferences = it.preferences.copy(vibeMode = false)) }
                inspectVibePanel(width, height, content = { App(model) }) { nodes ->
                    fun named(text: String) = nodes.filter {
                        it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(text) == true
                    }
                    val mode = named(t("vibe.switch_vibe")).single()
                    val settings = named(t("common.settings")).single()
                    assertEquals(0f, mode.boundsInRoot.left)
                    assertEquals(width.toFloat(), settings.boundsInRoot.right)
                    assertEquals(mode.boundsInRoot.top, settings.boundsInRoot.top)
                    assertTrue(named(tr("common.label_state", host.alias, t("common.expand"))).isNotEmpty())
                    if (height >= 440 && width >= 840) {
                        val hosts = named(t("workspace.hide_explorer")).single()
                        val sftp = named(t("workspace.open_sftp")).single()
                        assertEquals(0f, hosts.boundsInRoot.left)
                        assertTrue(sftp.boundsInRoot.top < hosts.boundsInRoot.top)
                        assertTrue(sftp.config.contains(SemanticsProperties.Disabled))
                    } else {
                        assertTrue(named(t("workspace.hide_explorer")).isEmpty())
                        assertTrue(named(t("workspace.open_sftp")).isEmpty())
                        assertTrue(named(t("mobile.manage_tmux")).single().config.contains(SemanticsProperties.Disabled))
                    }
                    assertTrue(mode.config[SemanticsActions.OnClick].action!!.invoke())
                    assertTrue(model.local.value.preferences.vibeMode)
                    assertTrue(created.isEmpty())
                }
            }
        }
    }

    // The IME can leave less space than the scrollable rail's content.
    private fun checkClippedManualRail(model: AppModel) = driveVibePanel(840, 60, content = {
        ManualRail(model, true, false, true, { fail("unexpected hosts click") }, { fail("unexpected SFTP click") }, { fail(it) })
    }) {
        fun center(label: String) = nodes().single {
            it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t(label)) == true
        }.boundsInRoot.center
        val hosts = center("workspace.hide_explorer")
        val below = hosts.copy(y = 72f)
        pointer(PointerEventType.Press, hosts, PointerType.Touch, holdMillis = 700)
        pointer(PointerEventType.Move, below, PointerType.Touch)
        pointer(PointerEventType.Release, below, PointerType.Touch)
        assertTrue(model.repository.read().preferences.androidSidebarOrder.isEmpty())

        // A quick swipe scrolls. Both centres are now within the first 48 pixels of the viewport.
        pointer(PointerEventType.Press, hosts.copy(y = 58f), PointerType.Touch)
        pointer(PointerEventType.Move, hosts.copy(y = 1f), PointerType.Touch)
        pointer(PointerEventType.Release, hosts.copy(y = 1f), PointerType.Touch)
        val first = center("workspace.hide_explorer")
        val second = center("workspace.open_sftp")
        assertTrue(first.y < second.y && second.y < 48f)
        pointer(PointerEventType.Press, second, PointerType.Mouse)
        pointer(PointerEventType.Move, first, PointerType.Mouse)
        assertEquals(first, center("workspace.open_sftp"))
        cancelPointer()
        assertEquals(second, center("workspace.open_sftp"))
        assertTrue(model.repository.read().preferences.androidSidebarOrder.isEmpty())
    }

    private fun checkManualRail(model: AppModel) = driveVibePanel(840, 600, content = { App(model) }) {
        fun icon(label: String) = nodes().single {
            it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t(label)) == true
        }
        fun checkDropEdge(label: String, upwards: Boolean) {
            val bounds = icon(label).boundsInRoot
            val pixels = image.toPixelMap()
            val x = bounds.center.x.toInt()
            val top = bounds.top.toInt()
            val bottom = bounds.bottom.toInt() - 1
            val outline = pixels[x, top]
            assertEquals(outline, pixels[x, bottom])
            assertEquals(outline, pixels[x, if (upwards) top + 3 else bottom - 3])
            assertNotEquals(outline, pixels[x, if (upwards) bottom - 3 else top + 3])
        }
        val hosts = icon("workspace.hide_explorer").boundsInRoot.center
        val files = icon("workspace.open_sftp").boundsInRoot.center
        assertTrue(hosts.y < files.y)
        pointer(PointerEventType.Press, hosts, PointerType.Touch, holdMillis = 700)
        pointer(PointerEventType.Release, hosts, PointerType.Touch)
        assertEquals(hosts, icon("workspace.hide_explorer").boundsInRoot.center)
        // Tiny finger drift across the boundary during a hold must not swap the buttons.
        val boundary = icon("workspace.open_sftp").boundsInRoot.top
        val above = hosts.copy(y = boundary - 1f)
        val below = hosts.copy(y = boundary + 1f)
        pointer(PointerEventType.Press, above, PointerType.Touch)
        pointer(PointerEventType.Move, below, PointerType.Touch, holdMillis = 700)
        assertEquals(hosts, icon("workspace.hide_explorer").boundsInRoot.center)
        pointer(PointerEventType.Release, below, PointerType.Touch)
        assertTrue(model.repository.read().preferences.androidSidebarOrder.isEmpty())
        // A short mouse drag across the same boundary needs no hold or finger-sized movement.
        pointer(PointerEventType.Press, above, PointerType.Mouse)
        pointer(PointerEventType.Move, below.copy(y = boundary + 4f), PointerType.Mouse)
        assertEquals(files, icon("workspace.hide_explorer").boundsInRoot.center)
        checkDropEdge("workspace.hide_explorer", upwards = false)
        cancelPointer()
        assertEquals(hosts, icon("workspace.hide_explorer").boundsInRoot.center)
        pointer(PointerEventType.Press, hosts, PointerType.Touch)
        pointer(PointerEventType.Move, files, PointerType.Touch)
        pointer(PointerEventType.Release, files, PointerType.Touch)
        val outside = files.copy(x = files.x + 100)
        pointer(PointerEventType.Press, hosts, PointerType.Mouse)
        pointer(PointerEventType.Move, files, PointerType.Mouse)
        pointer(PointerEventType.Move, outside, PointerType.Mouse)
        pointer(PointerEventType.Release, outside, PointerType.Mouse)
        assertEquals(hosts, icon("workspace.hide_explorer").boundsInRoot.center)
        assertTrue(model.local.value.preferences.androidSidebarOrder.isEmpty())

        // Disabling SFTP without a connection only disables opening it.
        pointer(PointerEventType.Press, files, PointerType.Mouse)
        pointer(PointerEventType.Move, hosts, PointerType.Mouse)
        checkDropEdge("workspace.open_sftp", upwards = true)
        assertTrue(model.repository.read().preferences.androidSidebarOrder.isEmpty())
        pointer(PointerEventType.Release, hosts, PointerType.Mouse)
        assertEquals(listOf("sftp", "hosts"), model.repository.read().preferences.androidSidebarOrder["manual"])
        assertEquals(files, icon("workspace.hide_explorer").boundsInRoot.center)
        assertTrue(icon("workspace.hide_explorer").config[SemanticsProperties.Selected])
        pointer(PointerEventType.Press, files, PointerType.Touch)
        pointer(PointerEventType.Release, files, PointerType.Touch)
        assertEquals(files, icon("workspace.explorer_title").boundsInRoot.center)
        pointer(PointerEventType.Press, files, PointerType.Mouse)
        val jitter = files.copy(y = files.y + 1f)
        pointer(PointerEventType.Move, jitter, PointerType.Mouse)
        pointer(PointerEventType.Release, jitter, PointerType.Mouse)
        assertEquals(files, icon("workspace.hide_explorer").boundsInRoot.center)
    }

    @Test fun imeProjectionKeepsEveryGroupAndLogicalTerminalSize() {
        val state = WorkspaceState(WorkspaceNode.Leaf("first"))
            .split("first", SplitAxis.Vertical, 1000f, 600f, newId = "second")
        val original = state.project(1000f, 600f, 600f)
        for (visible in listOf(550f, 400f, 200f, 450f, 600f)) {
            val projection = state.project(1000f, 600f, visible)
            assertTrue(projection.fits)
            assertEquals(original.logical, projection.logical)
            assertEquals(setOf("first", "second"), projection.visible.keys)
            assertEquals((visible - WorkspaceState.DIVIDER) / 2, projection.visible.getValue("first").height)
            assertEquals(1000f, projection.visible.getValue("second").width)
        }
        val smallerWindow = state.project(1000f, 300f, 200f)
        assertFalse(smallerWindow.fits)
        assertEquals(setOf(state.activeGroup), smallerWindow.visible.keys)
        assertEquals(300f, smallerWindow.logical.getValue(state.activeGroup).height)
    }
    @Test fun splitMoveMergeSelectionAndEmptyGroups() {
        var state = WorkspaceState(WorkspaceNode.Leaf("first")).add("a").add("b")
        state = state.split("first", SplitAxis.Horizontal, 1200f, 800f, newId = "second")
        assertNull(state.activeTab)
        state = state.add("c").move("a", "second", 0)
        assertEquals(listOf("a", "c"), state.groups.getValue("second").tabs)
        assertEquals("a", state.activeTab)
        state = state.select("b")
        assertEquals("first", state.activeGroup)
        state = state.close("b")
        assertTrue(state.groups.getValue("first").tabs.isEmpty())
        assertEquals(2, state.groups.size)
        state = state.activate("second").merge("second")
        assertEquals(listOf("a", "c"), state.groups.getValue("first").tabs)
        assertEquals("a", state.activeTab)
        assertEquals("first", state.activeGroup)
        assertEquals(state, state.merge("first"))
    }
    @Test fun minimumSpaceGroupLimitAndResizePreserveLayout() {
        var state = WorkspaceState(WorkspaceNode.Leaf("first"))
        assertEquals(state, state.split("first", SplitAxis.Horizontal, 565f, 800f))
        assertEquals(state, state.split("first", SplitAxis.Vertical, 800f, 365f))
        state = state.split("first", SplitAxis.Horizontal, 1000f, 800f, newId = "second")
        val id = state.root.id
        state = state.resize(id, .99f, 1000f, 800f)
        assertTrue(state.fits(1000f, 800f))
        assertTrue(state.root.rectangles(1000f, 800f).getValue("second").width >= 279.99f)
        val saved = state.root
        assertFalse(state.fits(500f, 100f))
        assertEquals(saved, state.root, "temporary projection cannot change saved ratios")
        state = WorkspaceState(WorkspaceNode.Leaf("g0"))
        repeat(15) { index -> state = state.split(state.activeGroup, SplitAxis.Horizontal, 40_000_000f, 800f, newId = "g${index + 1}") }
        assertEquals(16, state.groups.size)
        assertEquals(state, state.split(state.activeGroup, SplitAxis.Vertical, 40_000_000f, 800f))
    }
    @Test fun validatedDropsAndCancelledDragsDoNotMutateState() {
        val state = WorkspaceState(WorkspaceNode.Leaf("first")).add("a").add("b")
        val before = state.copy()
        assertFalse(state.canDrop("a", WorkspaceDrop("missing"), 1200f, 800f))
        assertFalse(state.canDrop("a", WorkspaceDrop("first", DropEdge.Left), 565f, 800f))
        assertTrue(state.canDrop("a", WorkspaceDrop("first", DropEdge.Top), 1200f, 800f))
        assertEquals(before, state, "preview and cancellation have no side effects")
        val moved = state.drop("a", WorkspaceDrop("first", DropEdge.Right), 1200f, 800f)
        assertEquals(2, moved.groups.size)
        assertEquals("a", moved.activeTab)
        assertEquals(listOf("b"), moved.groups.getValue("first").tabs)
        val reordered = state.drop("b", WorkspaceDrop("first", index = 0), 1200f, 800f)
        assertEquals(listOf("b", "a"), reordered.groups.getValue("first").tabs)
    }
    @Test fun geometryOnlyPersistenceAndMalformedFilesStartEmpty() {
        val directory = Files.createTempDirectory("dgl-workspace-layout").toFile()
        try {
            val repository = WorkspaceRepository(directory)
            val state = WorkspaceState(WorkspaceNode.Leaf("first")).add("secret-host-session-draft")
                .split("first", SplitAxis.Vertical, 1200f, 800f, newId = "second")
            repository.save(state.root)
            val file = java.io.File(directory, "workspace-layout.json")
            assertFalse(file.readText().contains("secret"))
            val restored = repository.read()
            assertEquals(state.root, restored.root)
            assertTrue(restored.groups.values.all { it.tabs.isEmpty() && it.selected == null })
            for (invalid in listOf("not json", "{}", file.readText().replace("0.5", "1.5"),
                file.readText().replace("second", "first"), "x".repeat(16385))) {
                file.writeText(invalid)
                assertEquals(1, repository.read().groups.size)
            }
        } finally { directory.deleteRecursively() }
    }
    @Test fun presetsSurviveClosedSessionsAndKeepEachHostsDirectory() = runBlocking {
        withModel { model, created ->
            val a = HostProfile("a", "first", "server", username = "me")
            val b = a.copy(id = "b", alias = "second")
            model.modify { it.copy(hosts = listOf(a, b)) }
            model.savePreset("a", null, "work", "/srv/project")
            model.savePreset("b", null, "work", "")
            assertFailsWith<IllegalArgumentException> { model.savePreset("a", null, "work", "") }
            assertFailsWith<IllegalArgumentException> { model.savePreset("a", "work", "renamed", "relative") }
            val presets = model.repository.read().sessionPresets
            assertEquals("/srv/project", presets.getValue("a").getValue("work"))
            val listed = RemoteState(sessions = listOf(RemoteSession("old", "work", 0)))
            assertEquals(listed, listed.forPresetList(presets.getValue("a"), live = true))
            assertTrue(listed.forPresetList(presets.getValue("a"), live = false).sessions.isEmpty())
            model.openPreset(a, "work", null)
            val client = created.single()
            val opened = CompletableDeferred<Pair<String, String>>()
            client.preset = { name, dir -> opened.complete(name to dir); "new-id" }
            client.status.value = ConnectionStatus(Phase.Selecting)
            assertEquals("work" to "/srv/project", withTimeout(2000) { opened.await() })
            model.removeConnection(client)
            model.savePreset("a", "work", "later", "/new")
            assertEquals(mapOf("later" to "/new"), model.repository.read().sessionPresets["a"])
            model.removePreset("a", "later")
            assertEquals(mapOf("b" to mapOf("work" to "")), model.repository.read().sessionPresets)
        }
    }
    @Test fun presetProgressFollowsThePendingClickPerHost() = runBlocking {
        withModel { model, created ->
            val a = HostProfile("a", "first", "server", username = "me")
            val b = a.copy(id = "b", alias = "second")
            model.modify { it.copy(hosts = listOf(a, b)) }
            model.savePreset("a", null, "work", "")
            model.savePreset("b", null, "work", "")
            model.savePreset("b", null, "other", "")
            model.openPreset(a, "work", null)
            assertEquals(mapOf("a" to "work"), model.openingPresets.value)
            val first = created.single()
            val started = CompletableDeferred<Unit>()
            val done = CompletableDeferred<String>()
            val calls = java.util.concurrent.atomic.AtomicInteger()
            first.preset = { _, _ -> calls.incrementAndGet(); started.complete(Unit); done.await() }
            first.status.value = ConnectionStatus(Phase.Selecting)
            withTimeout(2000) { started.await() }
            model.openPreset(a, "work", first)
            model.openPreset(b, "work", null)
            assertEquals(mapOf("a" to "work", "b" to "work"), model.openingPresets.value)
            val second = created.last()
            model.openPreset(b, "other", second)
            assertEquals("other", model.openingPresets.value["b"])
            done.complete("new-id")
            withTimeout(2000) { model.openingPresets.first { "a" !in it } }
            assertEquals(1, calls.get())
            assertEquals("new-id", first.targets.single().first())
            assertEquals(mapOf("b" to "other"), model.openingPresets.value)
            second.preset = { _, _ -> error("fixture failure") }
            second.status.value = ConnectionStatus(Phase.Selecting)
            withTimeout(2000) { model.openingPresets.first { it.isEmpty() } }
            assertContains(model.backgroundConnectionError.value.orEmpty(), "fixture failure")
            second.status.value = ConnectionStatus(Phase.Connecting)
            model.openPreset(b, "work", second)
            assertEquals("work", model.openingPresets.value["b"])
            model.removeConnection(second)
            withTimeout(2000) { model.openingPresets.first { it.isEmpty() } }
            assertTrue(second.targets.isEmpty())
        }
    }
    @Test fun sessionsReserveBeforeConnectAndReuseAcrossGroups() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("host", "alias", "example.test", username = "test")
            model.open(host)
            val source = created.single()
            source.session.value = "\$1"; source.status.value = ConnectionStatus(Phase.Ready)
            val font = model.terminalFont(source)
            font.beginGesture(); font.scale(1.5); font.endGesture()
            assertEquals(18, font.effective)
            model.changeWorkspace { it.split(it.activeGroup, SplitAxis.Horizontal, 1200f, 800f) }
            val secondGroup = model.workspace.value.activeGroup
            val second = model.openSession(source, "\$2") as Connection
            assertNull(model.terminalFont(second).overrideSize.value)
            assertSame(second, model.openSession(source, "\$2"))
            assertEquals(2, created.size, "a pending session must already have a reserved tab")
            assertEquals(secondGroup, model.workspace.value.activeGroup)
            second.session.value = "\$2"; second.pane.value = "%9"; second.status.value = ConnectionStatus(Phase.Ready, window = "@9")
            model.selectConnection(source)
            assertSame(second, model.openSession(source, "\$2"))
            assertEquals(secondGroup, model.workspace.value.activeGroup)
            assertTrue(second.targets.isEmpty(), "session reselection must retain its window and pane")
            assertEquals(1, second.connects)
            val tab = model.tabId(second)!!
            model.changeWorkspace { it.move(tab, it.root.leaves().first().id) }
            assertSame(second, model.tabClient(tab))
            assertSame(font, model.terminalFont(source), "tab movement and renderer lookup retain connection-owned font state")
            model.removeConnection(second)
            assertEquals(1, second.closes)
            assertNull(model.tabClient(tab))
            assertEquals(2, model.workspace.value.groups.size)
            val reopened = model.openSession(source, "\$2")!!
            assertNull(model.terminalFont(reopened).overrideSize.value)
        }
    }
    @Test fun freshHostListingsCloseOnlyTabsForMissingSessions() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("a", "A", "server", username = "test")
            val dead = host.copy(lastSession = "dead", lastPane = "%2")
            model.modify { it.copy(hosts = listOf(dead)) }
            model.open(host)
            val picker = created.last()
            model.openHostSession(host.copy(id = "b"), "dead")
            val otherHost = created.last()
            model.openHostSession(host, "live")
            val live = created.last()
            model.openHostSession(host, "dead")
            val missing = created.last()
            missing.sessionListFloor = 3L
            val missingTab = model.tabId(missing)!!
            // No successful inventory, or a result from before the target was bound.
            model.reconcileSessionTabs()
            live.sessionListing.value = SessionListing(3L, setOf("live"))
            model.reconcileSessionTabs()
            assertEquals(0, missing.closes)
            assertSame(missing, model.selected.value)
            // A newer source includes both sessions. A late response from a peer is older.
            missing.sessionListing.value = SessionListing(5L, setOf("dead", "live"))
            live.sessionListing.value = SessionListing(4L, setOf("live"))
            model.reconcileSessionTabs()
            assertEquals(0, missing.closes)
            live.sessionListing.value = SessionListing(6L, setOf("live"))
            model.reconcileSessionTabs()
            assertEquals(1, missing.closes)
            assertNull(model.tabClient(missingTab))
            assertSame(live, model.selected.value)
            assertNull(model.local.value.hosts.single().lastSession)
            assertNull(model.repository.read().hosts.single().lastPane)
            // Exercise the observer used by the Android runtime with an empty inventory.
            val watcher = launch { model.observeSessionTabs() }
            try {
                live.sessionListing.value = SessionListing(7L, emptySet())
                withTimeout(2000) { while (live in model.connections.value) yield() }
                assertEquals(listOf(picker, otherHost), model.connections.value)
                assertEquals(1, live.closes)
                assertEquals(1, missing.closes)
            } finally { watcher.cancelAndJoin() }
        }
    }
    @Test fun createdSessionsOpenLikeTheirRowsOnlyForTheirGeneration() = runBlocking {
        withModel { model, created ->
            model.workspaceEnabled = true
            model.open(HostProfile("host", "alias", "example.test", username = "test"))
            val source = created.single()
            // A selection tab without a session becomes the created session's tab.
            source.status.value = ConnectionStatus(Phase.Selecting)
            model.createSession(source, "first")
            source.creations.removeFirst().let { (name, opened) -> assertEquals("first", name); opened("\$1") }
            assertEquals(listOf(listOf<String?>("\$1", null, null)), source.targets)
            assertEquals(1, created.size)
            source.session.value = "\$1"; source.status.value = ConnectionStatus(Phase.Ready)
            // An attached tab keeps its session; the created one opens and takes the selection.
            model.createSession(source, "second")
            source.creations.removeFirst().second("\$2")
            assertEquals(2, created.size)
            assertSame(created.last(), model.selected.value)
            assertEquals("\$2", created.last().host.lastSession)
            // A completion from before a reconnect opens nothing.
            model.createSession(source, "late")
            val late = source.creations.removeFirst().second
            source.connect(); source.status.value = ConnectionStatus(Phase.Ready)
            late("\$3")
            assertEquals(2, created.size)
            // Without the workspace the same connection selects the session.
            model.workspaceEnabled = false
            model.createSession(source, "plain")
            source.creations.removeFirst().second("\$4")
            assertEquals(listOf<String?>("\$4", null, null), source.targets.last())
            assertEquals(2, created.size)
        }
        val sessions = RemoteState(sessions = listOf(RemoteSession("\$1", "work", 1), RemoteSession("\$2", "other", 0), RemoteSession("\$3", "work", 0)))
        assertEquals("\$3", sessions.createdSession(setOf("\$1"), "work"))
        assertNull(sessions.createdSession(setOf("\$1"), "missing"), "two other new sessions are ambiguous")
        assertEquals("\$2", sessions.createdSession(setOf("\$1", "\$3"), "renamed"), "tmux may store another name")
        assertNull(sessions.createdSession(sessions.sessions.mapTo(mutableSetOf()) { it.id }, "work"))
    }
    @Test fun staleConnectionGenerationsRejectDelayedTargetsAndModalGates() = runBlocking {
        withModel { model, created ->
            model.open(HostProfile("host", "alias", "example.test", username = "test"))
            val source = created.single()
            source.session.value = "\$1"; source.status.value = ConnectionStatus(Phase.Ready)
            assertNull(model.openSession(source, "\$2", expectedGeneration = source.generation - 1))
            assertEquals(1, created.size)
            val pending = model.openSession(source, "\$2", "@2", "%2") as Connection
            pending.generation++
            pending.session.value = "\$2"; pending.status.value = ConnectionStatus(Phase.Ready)
            delay(100)
            assertTrue(pending.targets.isEmpty())
            val shortcuts = model.shortcutInput(pending)
            shortcuts.toggle(TerminalShortcut.Ctrl)
            assertTrue(shortcuts.modifiers.value.control)
            val a = Any(); val b = Any()
            model.blockInput(a, true);
            assertEquals(TerminalModifiers(), shortcuts.modifiers.value)
            model.blockInput(a, false)
            shortcuts.toggle(TerminalShortcut.Alt)
            model.selectConnection(source)
            assertEquals(TerminalModifiers(), shortcuts.modifiers.value)
            model.selectConnection(pending)
            shortcuts.toggle(TerminalShortcut.Shift)
            model.foreground = true; model.foreground = false
            assertEquals(TerminalModifiers(), shortcuts.modifiers.value)
            model.blockInput(a, true); model.blockInput(b, true)
            assertTrue(model.inputBlocked(a))
            model.blockInput(b, false)
            assertFalse(model.inputBlocked(a)); assertTrue(model.inputBlocked())
            model.blockInput(a, false)
            assertFalse(model.inputBlocked())
        }
    }
    @Test fun notificationsReuseSessionTabsAndObserveEveryVisibleConnection() = runBlocking {
        val visible = MutableStateFlow<Set<String>>(emptySet())
        val inbox = object : AgentInbox {
            override fun tick(sources: List<Pair<String, AgentSnapshot>>, shown: Set<String>, settings: AgentNotificationSettings): AgentInboxResult {
                visible.value = shown; return AgentInboxResult()
            }
            override fun markRead(id: String) {}
        }
        withModel(inbox) { model, created ->
            model.workspaceEnabled = true
            model.open(HostProfile("host", "alias", "example.test", username = "test"))
            val first = created.single()
            first.session.value = "\$1"; first.status.value = ConnectionStatus(Phase.Ready, window = "@1")
            val second = model.openSession(first, "\$2") as Connection
            second.session.value = "\$2"; second.status.value = ConnectionStatus(Phase.Ready, window = "@2")
            for ((client, index) in listOf(first to 1, second to 2)) {
                client.pane.value = "%$index"
                client.remote.value = RemoteState(windows = listOf(RemoteWindow("@$index", "\$$index", "work", true, "")),
                    panes = listOf(RemotePane("%$index", "@$index", 80, 24, true, "", "sh")))
                client.agents.value = AgentSnapshot(server = "server", valid = true, observed_at = System.currentTimeMillis())
            }
            model.foreground = true; model.visibleConnections = setOf(first, second)
            withTimeout(2000) { while (visible.value.size != 2) delay(10) }
            assertTrue(visible.value.any { it.endsWith(":%1") } && visible.value.any { it.endsWith(":%2") })
            model.visibleConnections = setOf(second)
            withTimeout(2000) { while (visible.value.size != 1) delay(10) }
            assertTrue(visible.value.single().endsWith(":%2"))
            val observation = AgentObservation("\$2", "@2", "%2", "run", "actor", "Codex")
            first.agents.value = first.agents.value.copy(observations = listOf(observation))
            model.selectConnection(first)
            model.openAgentObservation(first, observation)
            assertSame(second, model.selected.value)
            assertEquals(2, created.size)
            assertTrue(first.targets.isEmpty())
        }
    }
    @Test fun vibeQuestionsAreFollowedInBothModesAndOpenTheirChat() = runBlocking {
        val followed = MutableStateFlow<Set<String>>(emptySet())
        val shown = MutableStateFlow<Set<String>>(emptySet())
        val read = mutableListOf<String>()
        val event = AgentEvent("ask", 0, "", "", "parent", "", "", "", "Claude", "Question", "question", 1)
        val notices = listOf(AgentNotice("lab", event, chat = VibeChat("p", "c", "app", "Fix login")),
            AgentNotice("gone", event, chat = VibeChat("p", "d", "app", "Old")))
        val inbox = object : AgentInbox {
            override fun followVibe(client: ClientConnection, settings: AgentNotificationSettings): Boolean {
                followed.value += client.host.id
                return client.host.id == "lab"
            }
            override fun tick(sources: List<Pair<String, AgentSnapshot>>, visible: Set<String>, settings: AgentNotificationSettings): AgentInboxResult {
                shown.value = visible
                return AgentInboxResult(notices)
            }
            override fun markRead(id: String) { read += id }
        }
        withModel(inbox) { model, _ ->
            val lab = HostProfile("lab", "Lab", "example.test", username = "test")
            val other = HostProfile("other", "Other", "other.test", username = "test")
            model.modify { it.copy(hosts = listOf(lab, other)) }
            model.appVisible.value = true
            model.expandHost(lab)
            model.open(other)
            val before = model.hostProbes.value.getValue("lab").used
            withTimeout(2000) { while (followed.value != setOf("lab", "other") || model.agentNotifications.value.isEmpty()) delay(10) }
            // The connection of a running request without a tab is still in use.
            withTimeout(2000) { while (model.hostProbes.value.getValue("lab").used == before) delay(10) }

            model.openAgentNotice(notices[1].id)
            assertFalse(model.local.value.preferences.vibeMode)
            assertEquals(t("agent.target_connection_closed"), model.agentNavigationError.value)

            model.openAgentNotice(notices[0].id)
            assertEquals(notices.map { it.id }.reversed(), read)
            assertTrue(model.local.value.preferences.vibeMode)
            assertEquals("lab", model.vibe.host)
            assertEquals(VibeScreen.Chat, model.vibe.screen)
            assertEquals("c", model.vibe.requestedPage?.conversation)

            // Only what the workspace draws in a focused window counts as seen.
            model.vibe.chatsOnScreen = setOf("c")
            assertTrue(shown.value.isEmpty())
            model.foreground = true
            withTimeout(2000) { while (shown.value != setOf(vibeChatKey("c"))) delay(10) }
            model.modify { it.copy(preferences = it.preferences.copy(vibeMode = false)) }
            withTimeout(2000) { while (shown.value.isNotEmpty()) delay(10) }
        }
    }
    private suspend fun withModel(inbox: AgentInbox = NoAgentInbox, test: suspend (AppModel, MutableList<Connection>) -> Unit) {
        val directory = Files.createTempDirectory("dgl-workspace-sessions").toFile()
        val created = mutableListOf<Connection>()
        val credentials = object : CredentialStore {
            override fun read(reference: String): Credential? = null
            override fun write(reference: String, credential: Credential) {}
            override fun delete(reference: String) {}
        }
        val keys = object : KeyTools {
            override fun ed25519(): GeneratedKey = error("unused")
            override fun publicKey(credential: Credential): String = error("unused")
        }
        val model = AppModel(LocalRepository(directory), credentials, "test", keys, inbox) { host, _, _, _ -> Connection(host).also { created += it } }
        try { test(model, created) } finally { model.close(); directory.deleteRecursively() }
    }
    @Test fun agentReviewSharesSettingsAndRejectsAReplacedConnection() {
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        val state = vibeJson.decodeFromString<VibeHostOverview>("""{
            "version":5,"connected":true,"installed":true,"agents":[
              {"agent":"Claude","token":"checked","config":{"agent":"Claude","supported":true,
                "status_collection":{"supported":true,"installed":false}}},
              {"agent":"Codex","config":{"agent":"Codex","supported":true,"removable":true,
                "status_collection":{"supported":true,"installed":true}}},
              {"agent":"Agy","config":{"agent":"Agy","supported":false,"removable":true}}
            ]}""")
        val configs = state.agents.map { assertNotNull(it.config) }
        val host = HookReview("host", true, configs.first(), configs)
        assertEquals(setOf("Claude"), host.targets)
        assertTrue(host.statusAgents.isEmpty())
        host.select("Agy", true)
        host.select("Codex", true)
        assertEquals(setOf("Claude", "Codex"), host.targets)
        assertEquals(setOf("Codex"), host.statusAgents)
        host.select("Codex", false)
        assertTrue(host.statusAgents.isEmpty())
        val removal = HookReview("host", false, configs[1], configs)
        assertNull(removal.detailChoice)
        assertTrue(removal.statusAgents.isEmpty())
        view.accept(view.host, state)
        val review = HookReview("checked", true, configs.first())
        view.reviewHooks(review)
        assertTrue(client.requests.isEmpty())
        assertEquals(false, review.detailChoice)
        review.collect("Claude", true)
        val prompt = assertNotNull(view.prompt)
        assertSame(review, prompt.hooks)
        prompt.confirm("")
        assertEquals(command("hook", "agent" to "Claude", "install" to true, "token" to "checked",
            "confirmed" to true, "detailed" to true).toString(), client.requests.single())
        assertEquals("Claude", view.overview.busyAgent)
        view.accept(view.host, state)
        view.reviewHooks(review)
        val stale = assertNotNull(view.prompt)
        client.connect()
        view.bind(client)
        view.accept(view.host, state)
        stale.confirm("")
        assertEquals(1, client.requests.size)
        assertEquals(t("vibe.stale"), view.warning)
    }
    @Test fun vibeSetupOnAnotherHostDoesNotSelectOrAttachATerminal() = runBlocking {
        withModel { model, created ->
            val work = HostProfile("work", "Work", "work.test", username = "test")
            val lab = HostProfile("lab", "Lab", "lab.test", username = "test", lastSession = "editor")
            model.modify { it.copy(hosts = listOf(work, lab), preferences = it.preferences.copy(vibeMode = true, vibeYolo = true)) }
            model.appVisible.value = true
            model.open(work)
            val terminal = created.single()
            val view = model.vibe
            view.host = work.id
            view.go(VibeScreen.Chat)
            view.go(VibeScreen.Projects)
            view.browseHost = lab.id
            model.connectVibeHost(lab)
            val probe = assertNotNull(model.hostProbes.value[lab.id])
            assertTrue(probe.live)
            assertNull(probe.client.host.lastSession)
            assertSame(terminal, model.connections.value.single())
            assertSame(terminal, model.selected.value)
            view.back()
            assertSame(terminal, model.selected.value)
            assertEquals(work.id, view.projectHost)
        }
    }

    @Test fun vibeHostBrowsingKeepsTheActiveChatUntilRegistrationIsAcknowledged() {
        val view = VibeMemory()
        val work = Connection(HostProfile("work", "Work", "work.test", username = "test"))
        val lab = Connection(HostProfile("lab", "Lab", "lab.test", username = "test"))
        view.bind(work)
        view.bind(lab)
        view.host = work.host.id
        val state = VibeHostOverview(version = 5, connected = true, installed = true)
        view.accept("work", state.copy(project = "original", conversation = "chat"))
        view.accept("lab", state)
        view.go(VibeScreen.Chat)
        view.tabs.resize(true, view)
        val tab = view.tabs.selected
        val draft = TextFieldValue("original draft")
        view.drafts[view.key] = draft
        view.go(VibeScreen.Projects)
        view.browseHost = "lab"
        view.registerProject()
        assertNotNull(view.prompt).confirm("/my-project")
        assertEquals(command("register", "text" to "/my-project", "confirmed" to true).toString(), lab.requests.single())
        assertTrue(work.requests.isEmpty())
        val registered = state.copy(version = 6, project = "new", projects = listOf(VibeProject(id = "new")))
        view.accept("lab", registered.copy(ack = "other-request"))
        assertEquals("work:original:chat", view.key)
        assertEquals(tab, view.tabs.selected)
        assertEquals(draft, view.drafts[view.key])
        view.registerProject()
        assertNotNull(view.prompt).confirm("/another")
        view.accept("lab", registered.copy(version = 7, ack = "request-2"))
        assertNull(view.popup)
        assertEquals("lab", view.host)
        assertEquals("new", view.pending.str("project"))
        assertEquals(draft, view.drafts["work:original:chat"])
        assertTrue(work.requests.isEmpty())
    }

    @Test fun vibeProjectPickerKeepsDraftAndRegistersOnlyTheConfirmedHostFolder() {
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        val state = VibeHostOverview(version = 5, connected = true, installed = true, ack = "earlier")
        view.accept(view.host, state)
        view.registerProject()
        val form = assertNotNull(view.prompt)
        val picker = assertNotNull(form.folders)
        val draft = TextFieldValue("/manually typed")
        view.response = draft
        view.browseFolders(picker)
        assertEquals(command("folders", "path" to "", "page" to 0).toString(), client.requests.single())
        assertFalse(view.overview.busy)
        val home = vibeJson.decodeFromString<VibeFolders>("""{
            "id":"request-1","path":"/home/user","parent":"/home",
            "entries":[{"name":"한 글","path":"/home/user/한 글"}]
        }""")
        view.accept(view.host, state.copy(version = 7, folders = home))
        view.browseFolders(picker, home.entries.single().path)
        view.useFolder(picker, home)
        assertEquals(draft, view.response)
        assertEquals("request-2", picker.request)
        val failed = VibeFolders(id = "request-2", failed = true, path = home.entries.single().path)
        view.accept(view.host, state.copy(version = 9, folders = failed))
        view.useFolder(picker, failed)
        assertEquals(draft, view.response)
        picker.request = null
        view.browseFolders(picker)
        val folder = home.copy(id = "request-3", path = "C:\\작업\\日本 語", entries = emptyList())
        view.accept(view.host, state.copy(version = 11, folders = folder))
        view.useFolder(picker, folder)
        assertEquals(folder.path, view.response.text)
        assertNull(picker.request)
        assertEquals("earlier", view.overview.ack)
        assertEquals(3, client.requests.size)
        form.confirm(view.response.text)
        assertEquals(command("register", "text" to folder.path, "confirmed" to true).toString(), client.requests.last())
        assertNull(view.prompt)
        view.accept(view.host, state.copy(version = 12))
        view.registerProject()
        val next = assertNotNull(view.prompt)
        view.browseFolders(assertNotNull(next.folders))
        client.connect()
        view.bind(client)
        view.accept(view.host, state.copy(version = 13, folders = folder))
        next.confirm("stale")
        assertEquals(5, client.requests.size)
        assertNull(view.prompt)
    }
    @Test fun vibeImportsSessionOnceAndKeepsItsSelectedPane() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("lab", "Lab", "example.test", username = "test")
            model.modify { it.copy(hosts = listOf(host)) }
            model.appVisible.value = true
            model.open(host)
            val client = created.single()
            val target = RemoteSession("$3", "work", 1)
            client.status.value = ConnectionStatus(Phase.Ready)
            client.session.value = target.id
            client.pane.value = "%4"
            client.remote.value = RemoteState(sessions = listOf(target))
            val view = model.vibe
            model.openVibeSession(client, client.generation, target.id, target.name)
            assertTrue(model.local.value.preferences.vibeMode)
            assertEquals(host.id, view.host)
            val state = VibeHostOverview(version = 1, connected = true, installed = false)
            view.accept(host.id, state)
            view.advanceSessionImport(model)
            assertTrue(client.requests.isEmpty())
            val installed = state.copy(version = 2, installed = true)
            view.accept(host.id, installed)
            repeat(2) { i ->
                if (i > 0) {
                    view.registerProject()
                    view.pickSession(assertNotNull(view.prompt?.folders))
                    assertNotNull(view.prompt?.sessions).choose(target)
                }
                view.advanceSessionImport(model)
                val dialog = assertNotNull(view.prompt?.sessions)
                assertEquals(command("sessionFolder", "session" to target.id, "name" to target.name).toString(), client.requests.last())
                val page = VibeFolders(id = assertNotNull(dialog.preview), path = "/work/src",
                    tmux = VibeSession(target.id, target.name, "/work"))
                view.accept(host.id, view.overview.copy(version = 3L + i*2, folders = page))
                view.importSession(dialog, page, "/elsewhere")
                view.importSession(dialog, page.copy(id = "late"), "/work")
                assertNull(dialog.submitted)
                view.importSession(dialog, page, "/work")
                view.importSession(dialog, page, "/work")
                assertEquals(command("importSession", "preview" to page.id, "path" to "/work", "confirmed" to true).toString(), client.requests.last())
                assertEquals(2 + i*2, client.requests.size)
                view.accept(host.id, installed.copy(version = 4L + i*2, ack = assertNotNull(dialog.submitted).first,
                    projects = listOf(VibeProject("project","Existing","/work")), project = "project", conversation = "chat"))
                view.advanceSessionImport(model)
                assertNull(view.prompt)
                assertEquals(VibeScreen.Terminal, view.screen)
                assertSame(client, view.currentTerminal(model.connections.value))
                assertSame(client, view.terminals.getValue(view.scope).single())
            }
            assertEquals(1, created.size)
            assertTrue(client.creations.isEmpty() && client.targets.isEmpty())
            assertEquals("%4", client.pane.value)
        }
    }
    @Test fun vibeImportsFromAHostListingWithoutCreatingAnotherTmuxSession() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("lab", "Lab", "example.test", username = "test")
            model.modify { it.copy(hosts = listOf(host)) }
            model.appVisible.value = true
            model.expandHost(host)
            val listing = created.single()
            listing.status.value = ConnectionStatus(Phase.Selecting)
            listing.remote.value = RemoteState(sessions = listOf(RemoteSession("$7", "dev", 0)))
            model.openVibeSession(listing, listing.generation, "$7", "dev")
            val view = model.vibe
            val state = VibeHostOverview(version = 1, connected = true, installed = true)
            view.accept(host.id, state)
            view.advanceSessionImport(model)
            val page = vibeJson.decodeFromString<VibeFolders>("""{
                "id":"request-1","path":"/src","tmux":{"session":"$7","name":"dev","token":"123:45:%6","root":""}
            }""")
            view.accept(host.id, state.copy(version = 2, folders = page))
            view.importSession(assertNotNull(view.prompt?.sessions), page, page.path)
            assertTrue(model.connections.value.isEmpty())
            view.accept(host.id, state.copy(version = 3, ack = "request-2", project = "p",
                projects = listOf(VibeProject("p", "src", "/src"))))
            view.advanceSessionImport(model)
            val tab = model.connections.value.single()
            assertEquals("$7", tab.host.lastSession)
            assertNull(tab.host.lastPane)
            assertSame(tab, view.terminal)
            assertTrue(created.all { it.creations.isEmpty() && it.targets.isEmpty() })
            view.bind(tab)
            assertEquals(command("snapshot", "project" to "p", "conversation" to ""), view.pending)
            assertNull(view.prompt)
            assertEquals(2, listing.requests.size)
        }
    }
    @Test fun vibeSessionImportRejectsReplacedConnectionsAndMismatchedReceipts() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("lab", "Lab", "example.test", username = "test")
            model.modify { it.copy(hosts = listOf(host)) }
            model.appVisible.value = true
            model.open(host)
            val client = created.single()
            val target = RemoteSession("$2", "work", 0)
            client.status.value = ConnectionStatus(Phase.Selecting)
            client.remote.value = RemoteState(sessions = listOf(target))
            model.openVibeSession(client, client.generation - 1, target.id, target.name)
            assertFalse(model.local.value.preferences.vibeMode)
            val view = model.vibe
            model.openVibeSession(client, client.generation, target.id, target.name)
            val state = VibeHostOverview(version = 1, connected = true, installed = true)
            view.accept(host.id, state)
            view.advanceSessionImport(model)
            val dialog = assertNotNull(view.prompt?.sessions)
            val page = VibeFolders(id = "request-1", path = "/src", tmux = VibeSession(target.id, target.name))
            view.accept(host.id, state.copy(version = 2, folders = page))
            view.importSession(dialog, page, "/src")
            view.accept(host.id, state.copy(version = 3, ack = "unrelated", project = "p",
                projects = listOf(VibeProject("p", "src", "/src"))))
            view.advanceSessionImport(model)
            assertNull(view.prompt)
            assertNull(view.terminal)
            assertTrue(client.targets.isEmpty())
            view.registerProject()
            view.pickSession(assertNotNull(view.prompt?.folders))
            assertNotNull(view.prompt?.sessions).choose(target)
            client.connect()
            view.bind(client)
            view.advanceSessionImport(model)
            assertNull(view.prompt)
            assertEquals(2, client.requests.size)
        }
    }
    @Test fun vibeHostRemovalForgetsPreviewsEvenAfterDisconnect() = runBlocking {
        withModel { model, _ ->
            val view = model.vibe
            val tabs = view.tabs
            tabs.resize(true, view)
            val profiles = listOf("lab", "old", "lab-other").map { HostProfile(it, it, "example.test", username = "test") }
            model.modify { it.copy(hosts = profiles) }
            val pages = profiles.associate { profile ->
                view.host = profile.id
                view.bind(Connection(profile))
                val state = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
                    messages = listOf(VibeMessage(body = profile.id)))
                view.accept(profile.id, state)
                view.go(VibeScreen.Chat)
                val page = assertNotNull(tabs.selected)
                tabs.remember(profile.id, state)
                view.go(VibeScreen.Home)
                profile.id to page
            }
            view.unbind("old")
            for (page in pages.values) assertNotNull(tabs.snapshot(page))
            model.modify { it.copy(hosts = profiles.takeLast(1), preferences = it.preferences.copy(vibeYolo = true)) }
            inspectVibePanel(960, 540, content = { VibeWorkspace(model, {}, {}, {}) }) {
                assertTrue(view.clients.isEmpty())
                assertEquals(setOf("lab-other"), view.hosts.keys.toSet())
                assertNull(tabs.snapshot(pages.getValue("lab")))
                assertNull(tabs.snapshot(pages.getValue("old")))
                tabs.remember("old", VibeHostOverview(project = "p", conversation = "c"), preview = true)
                assertNull(tabs.snapshot(pages.getValue("old")))
                assertEquals("lab-other", tabs.snapshot(pages.getValue("lab-other"))?.messages?.single()?.body)
            }
        }
    }

    @Test fun vibeImagesAndFullPathsOpenThePreviewAndTextStaysInTheEditor() {
        for ((link, preview) in listOf("docs/login.png" to "/work/docs/login.png", "/tmp/a.png" to "/tmp/a.png",
            "/work/src/main.rs:42" to "/work/src/main.rs:42", "~/out/report.md" to "~/out/report.md",
            "src/lib.rs" to null, "a.svg" to null)) assertEquals(preview, previewLink("/work/", link), link)
        assertEquals("C:\\work/a b.webp", previewLink("C:\\work", "a b.webp"))
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        view.accept(view.host, VibeHostOverview(connected = true, installed = true, project = "p",
            projects = listOf(VibeProject("p", path = "/work"))))
        view.openFile("docs/Login.PNG")
        assertEquals("/work/docs/Login.PNG", view.preview?.path)
        assertTrue(client.requests.isEmpty())
        view.preview = null
        view.openFile("src/lib.rs")
        assertNull(view.preview)
        assertEquals(command("file", "name" to "src/lib.rs").toString(), client.requests.single())
    }

    @Test fun vibeYoloCapSavesModeAndCountTogetherAndNeedsARunnerThatKnowsIt() {
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        fun show(cap: String) {
            val config = vibeJson.parseToJsonElement("""{"orchestrate":true,"roles":{"review":{}}$cap}""")
            view.accept(view.host, VibeHostOverview(connected = true, installed = true, project = "p",
                projects = listOf(VibeProject("p", settings = config))))
            view.go(VibeScreen.Chat)
            view.showCategory(VibeCategory.Collaboration)
        }
        fun panel(check: (List<SemanticsNode>) -> Unit) =
            inspectVibePanel(320, 2400, content = { view.AgentSettings({}, narrow = true) }, check = check)
        fun has(nodes: List<SemanticsNode>, label: String) = runCatching { nodes.vibeControl(label) }.isSuccess
        for ((label, mode, count) in listOf(Triple(t("vibe.cap_block"), "block", 48),
            Triple(tr("vibe.cap_tasks", 96), "warn", 96))) {
            show(""","yoloCap":{"mode":"warn","tasks":48}""")
            panel { assertTrue(it.vibeControl(label).config[SemanticsActions.OnClick].action!!.invoke()) }
            assertEquals(command("yoloCap", "mode" to mode, "tasks" to count).toString(), client.requests.last())
        }
        show(""","yoloCap":{"mode":"off","tasks":48}""")
        panel {
            assertTrue(has(it, t("vibe.cap_off")))
            assertFalse(has(it, tr("vibe.cap_tasks", 48)))
        }
        show("")
        panel { assertFalse(has(it, t("vibe.cap_off"))) }
        assertEquals(2, client.requests.size)
    }

    @Test fun vibeProjectSwitchesSubmitDirectlyOnlyWhenReadyAndRoleRemovalStillAsks() {
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        val config = vibeJson.parseToJsonElement("""{"orchestrate":true,"isolate":true,"roles":{"review":{}}}""")
        val ready = VibeHostOverview(connected = true, installed = true, project = "p", projects = listOf(VibeProject("p", settings = config)))
        view.go(VibeScreen.Chat)
        for ((category, field, label) in listOf(
            Triple(VibeCategory.Collaboration, "autoPlan", "vibe.auto_plan"),
            Triple(VibeCategory.Git, "isolate", "vibe.isolate"),
            Triple(VibeCategory.Git, "autoApply", "vibe.auto_apply"),
        )) {
            view.accept(view.host, ready)
            view.showCategory(category)
            inspectVibePanel(320, 480, content = { view.AgentSettings({}, narrow = true) }) { nodes ->
                val toggle = nodes.vibeControl(t(label))
                assertEquals(Role.Switch, toggle.config[SemanticsProperties.Role])
                assertFalse(toggle.config.contains(SemanticsProperties.Disabled))
                assertTrue(toggle.config[SemanticsActions.OnClick].action!!.invoke())
            }
            assertTrue(view.overview.busy)
            assertNull(view.prompt)
            assertEquals(command("toggle", "field" to field).toString(), client.requests.last())
        }
        assertEquals(3, client.requests.size)
        view.accept(view.host, ready)
        inspectVibePanel(320, 480, content = { view.AgentSettings({}, narrow = true) }) { nodes ->
            val toggle = nodes.vibeControl(t("vibe.isolate"))
            view.accept(view.host, ready.copy(version = ready.version + 1))
            assertTrue(toggle.config[SemanticsActions.OnClick].action!!.invoke())
            assertEquals(t("vibe.stale"), view.warning)
            assertFalse(view.overview.busy)
            assertEquals(3, client.requests.size)
        }
        for (state in listOf(ready.copy(busy = true), ready.copy(connected = false), ready)) {
            view.accept(view.host, state)
            if (state == ready) view.pending = command("snapshot", "project" to "p")
            inspectVibePanel(320, 480, content = { view.AgentSettings({}, narrow = true) }) { nodes ->
                assertTrue(nodes.vibeControl(t("vibe.isolate")).config.contains(SemanticsProperties.Disabled))
                assertTrue(nodes.vibeControl(t("vibe.auto_apply")).config.contains(SemanticsProperties.Disabled))
            }
        }
        view.pending = null
        view.showCategory(VibeCategory.ModelsRoles)
        inspectVibePanel(320, 480, content = { view.AgentSettings({}, narrow = true) }) { nodes ->
            assertTrue(nodes.vibeControl(t("vibe.delete")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertEquals(3, client.requests.size)
        assertNotNull(view.prompt).confirm("")
        assertEquals(command("removeRole", "role" to "review", "confirmed" to true).toString(), client.requests.last())
    }

    @Test fun vibeRoleNamesComeFirstAndModelSelectionReturnsToTheList() {
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        val config = vibeJson.parseToJsonElement(
            """{"roles":{"QA":{"agent":"Codex","model":"fixture","effort":"","prompt":"Check retries"}}}""")
        val ready = VibeHostOverview(connected = true, installed = true, project = "p",
            projects = listOf(VibeProject("p", settings = config)),
            agents = listOf(VibeAgent("Claude", active = true, models = mapOf("other" to listOf("low")))))
        view.accept(view.host, ready)
        view.go(VibeScreen.Chat)
        view.showCategory(VibeCategory.ModelsRoles)
        fun click(label: String) {
            inspectVibePanel(320, 640, content = { view.AgentSettings({}, narrow = true) }) { nodes ->
                val button = nodes.vibeControl(label)
                assertTrue(button.boundsInRoot.right <= 320 && button.boundsInRoot.bottom <= 640)
                assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
            }
        }
        fun enter(text: String) {
            val form = assertNotNull(view.prompt)
            assertNull(form.roleError!!.invoke(text))
            view.prompt = null
            form.confirm(text)
        }
        click(t("vibe.add_role"))
        assertEquals(VibeScreen.Settings, view.popup)
        val error = assertNotNull(view.prompt?.roleError)
        assertNotNull(error(" QA "))
        assertNotNull(error(" "))
        assertNotNull(error("글".repeat(49)))
        enter(" Review ")
        assertTrue(view.modelsOverSettings)
        assertTrue(client.requests.isEmpty())
        view.back()
        click(t("vibe.add_role"))
        assertTrue(view.response.text.isEmpty())
        enter(" Review ")
        click("low")
        assertNull(view.prompt)
        assertEquals(VibeScreen.Settings, view.popup)
        assertEquals(VibeCategory.ModelsRoles, view.category)
        val add = vibeJson.parseToJsonElement(client.requests.single())
        assertEquals("add", add.str("picker"))
        assertEquals("Review", add.str("text"))
        assertEquals("low", add.getField("profile").str("effort"))
        view.accept(view.host, ready)
        click(t("vibe.rename"))
        assertEquals("QA", view.response.text)
        enter("Tester")
        assertEquals("renameRole", vibeJson.parseToJsonElement(client.requests.last()).str("op"))
        view.accept(view.host, ready)
        click(t("vibe.role_prompt"))
        assertEquals("Check retries", view.response.text)
        assertNotNull(view.prompt?.roleError?.invoke("글".repeat(257)))
        view.accept(view.host, ready.copy(version = ready.version + 1))
        enter("")
        assertEquals(JsonPrimitive(""), vibeJson.parseToJsonElement(client.requests.last()).getField("text"))
        val saved = client.requests.size
        view.accept(view.host, ready)
        click(t("vibe.rename"))
        view.accept(view.host, ready.copy(version = ready.version + 1,
            projects = listOf(ready.projects.single().copy(revision = 1))))
        enter("Late edit")
        assertEquals(saved, client.requests.size)
        assertEquals(t("vibe.stale"), view.warning)
        view.accept(view.host, ready)
        click(t("vibe.change_model"))
        click("low")
        assertEquals("role:QA", vibeJson.parseToJsonElement(client.requests.last()).str("picker"))
        assertEquals(VibeScreen.Settings, view.popup)
    }

    @Test fun vibeSetupSavesOnlyAConfirmedChoiceBeforeConnecting() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("lab", "Lab", "example.test", username = "test")
            model.appVisible.value = true
            for ((width, height) in listOf(320 to 480, 840 to 360)) for (turnedOff in listOf(false, true)) {
                model.modify { it.copy(hosts = listOf(host), preferences = it.preferences.copy(
                    vibeMode = true, vibeYolo = null, vibeAuto = listOf(host.id))) }
                var left = 0
                inspectVibePanel(width, height, content = { VibeWorkspace(model, { left++ }, {}, {}) }) { nodes ->
                    val toggle = nodes.vibeControl(t("vibe.yolo"))
                    assertEquals(Role.Switch, toggle.config[SemanticsProperties.Role])
                    assertEquals(androidx.compose.ui.state.ToggleableState.On, toggle.config[SemanticsProperties.ToggleableState])
                    val back = nodes.single { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t("vibe.switch_manual")) == true }
                    val gear = nodes.single { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t("common.settings")) == true }
                    assertEquals(0f, back.boundsInRoot.left)
                    assertEquals(width.toFloat(), gear.boundsInRoot.right)
                    assertTrue(back.config[SemanticsActions.OnClick].action!!.invoke())
                    assertEquals(1, left)
                    assertNull(model.local.value.preferences.vibeYolo)
                    assertTrue(created.isEmpty())
                    if (turnedOff) assertTrue(toggle.config[SemanticsActions.OnClick].action!!.invoke())
                    assertNull(model.local.value.preferences.vibeYolo)
                    assertTrue(nodes.vibeControl(t("vibe.intro_start")).config[SemanticsActions.OnClick].action!!.invoke())
                }
                assertEquals(!turnedOff, model.local.value.preferences.vibeYolo)
            }
        }
    }

    @Test fun vibeRunnerOnlyUpdatesTheSelectedCurrentHostAndOffersManualRetry() = runBlocking {
        val prefs = vibeJson.decodeFromString<Preferences>("""{"vibeAuto":["lab"]}""")
        assertFalse(prefs.vibeRunnerAutoUpdate)
        assertTrue(vibeJson.decodeFromString<Preferences>(vibeJson.encodeToString(
            Preferences.serializer(), prefs.copy(vibeRunnerAutoUpdate = true))).vibeRunnerAutoUpdate)
        val host = HostProfile("lab", "Lab", "example.test", username = "test")
        val client = Connection(host)
        client.status.value = ConnectionStatus(Phase.Ready)
        val view = VibeMemory()
        view.bind(client)
        view.host = host.id
        val offered = vibeJson.decodeFromString<VibeHostOverview>("""{"version":1,"connected":true,
            "runner":{"installedVersion":"1.2.3.9","bundledVersion":"1.2.3.10","installedNewer":false,
            "updateAvailable":true,"canAutoUpdate":true}}""")
        val info = assertNotNull(offered.runner)
        withModel { model, created ->
            model.modify { it.copy(hosts = listOf(host), preferences = prefs.copy(vibeMode = true)) }
            model.appVisible.value = true
            model.open(host)
            val tab = created.single()
            tab.status.value = ConnectionStatus(Phase.Ready)
            val picker = model.vibe
            picker.bind(tab)
            picker.host = host.id
            picker.go(VibeScreen.Projects)
            picker.accept(host.id, offered)
            inspectVibePanel(360, 760, content = { picker.ProjectList(model) {} }) { nodes ->
                val toggle = nodes.vibeControl(t("vibe.runner_auto"))
                assertEquals(Role.Switch, toggle.config[SemanticsProperties.Role])
                assertTrue(nodes.vibeControl(t("vibe.runner_reinstall")).config[SemanticsActions.OnClick].action!!.invoke())
                assertNotNull(picker.prompt)
                picker.prompt = null
                assertTrue(toggle.config[SemanticsActions.OnClick].action!!.invoke())
            }
            assertTrue(model.local.value.preferences.vibeRunnerAutoUpdate)
            model.modify { it.copy(hosts = listOf(host.copy(username = "changed"))) }
            picker.autoUpdateRunner(tab, true)
            assertTrue(tab.requests.isEmpty())
        }
        view.accept(host.id, offered)
        view.autoUpdateRunner(client, true) // Home is read-only.
        view.go(VibeScreen.Projects)
        view.autoUpdateRunner(client, false)
        assertTrue(client.requests.isEmpty())
        assertTrue(offered.runnerNotice.contains("1.2.3.9") && offered.runnerNotice.contains("1.2.3.10"))
        assertEquals(t("vibe.runner_reinstall"), offered.runnerAction)
        view.confirmInstall()
        val prompt = assertNotNull(view.prompt)
        assertTrue(prompt.context.contains(host.alias) && prompt.context.contains(t("vibe.consent")))
        view.browseHost = "other"
        prompt.confirm("")
        view.autoUpdateRunner(client, true)
        view.browseHost = null
        view.prompt = null
        client.status.value = ConnectionStatus(Phase.Reconnecting)
        view.autoUpdateRunner(client, true)
        client.status.value = ConnectionStatus(Phase.Ready)
        assertTrue(client.requests.isEmpty())
        repeat(3) { view.autoUpdateRunner(client, true) }
        assertEquals(command("install", "confirmed" to true, "automatic" to true).toString(), client.requests.single())
        assertNull(view.overview.runnerAction)
        val failed = offered.copy(version = 3, error = "failed", runner = info.copy(canAutoUpdate = false))
        view.accept(host.id, failed)
        view.autoUpdateRunner(client, true)
        assertEquals(1, client.requests.size)
        view.confirmInstall()
        val retry = assertNotNull(view.prompt)
        retry.confirm("")
        retry.confirm("")
        assertEquals(2, client.requests.size)
        assertEquals(command("install", "confirmed" to true).toString(), client.requests.last())
        view.accept(host.id, offered.copy(version = 5))
        view.confirmInstall()
        val stale = assertNotNull(view.prompt)
        client.connect()
        view.bind(client)
        client.status.value = ConnectionStatus(Phase.Ready)
        view.accept(host.id, offered.copy(version = 5))
        stale.confirm("")
        assertEquals(2, client.requests.size)
        assertNull(offered.copy(installed = true).runnerAction)
        assertEquals(tr("vibe.runner_update", "1.2.3.9", "1.2.3.10"), offered.runnerNotice)
        val newer = offered.copy(runner = info.copy(installedVersion = "1.2.3.11", updateAvailable = false,
            installedNewer = true, canAutoUpdate = false))
        assertEquals(tr("vibe.runner_newer", "1.2.3.11", "1.2.3.10"), newer.runnerNotice)
        assertEquals(t("vibe.runner_downgrade"), newer.runnerAction)
        assertEquals(tr("vibe.runner_different", "1.2.3.10"), offered.copy(runner = info.copy(
            installedVersion = "1.2.3.10", updateAvailable = false, canAutoUpdate = false)).runnerNotice)
        assertEquals(t("vibe.install"), offered.copy(runner = info.copy(installedVersion = "")).runnerAction)
        assertEquals(tr("vibe.runner_unknown", info.bundledVersion),
            offered.copy(runner = info.copy(installedVersion = "?")).runnerNotice)
    }

    @Test fun vibeNewRunsCarryTheDevicePermissionAndOtherRequestsDoNot() {
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        var yolo = true
        val view = VibeMemory(yolo = { yolo })
        view.host = client.host.id
        view.bind(client)
        val ready = VibeHostOverview(connected = true, installed = true, project = "p", conversation = "c",
            projects = listOf(VibeProject("p", settings = vibeJson.parseToJsonElement("{}"))))
        view.go(VibeScreen.Chat)
        for (choice in listOf(true, false)) for (op in listOf("send", "restart", "revise", "decide", "orchestrate")) {
            yolo = choice
            view.accept(view.host, ready)
            assertNotNull(view.submit(command(op, "text" to "work")))
            val sent = vibeJson.parseToJsonElement(client.requests.last()) as JsonObject
            assertEquals(if (op in listOf("send", "restart")) JsonPrimitive(choice) else null, sent["yolo"], op)
        }
        // The settings page and the composer edit the same device preference without a host request.
        view.accept(view.host, ready)
        view.showCategory(VibeCategory.Agents)
        val count = client.requests.size
        inspectVibePanel(320, 480, content = { view.AgentSettings({}, narrow = true, yolo) { yolo = it } }) { nodes ->
            assertTrue(nodes.vibeControl(t("vibe.yolo")).config[SemanticsActions.OnClick].action!!.invoke())
        }
        assertTrue(yolo)
        assertEquals(count, client.requests.size)
    }

    @Test fun vibeEnterSendsTheCommittedDraftOnceAndWaitsForItsReceipt() {
        val client = Connection(HostProfile("lab", "Lab", "example.test", username = "test"))
        val view = VibeMemory()
        view.host = client.host.id
        view.bind(client)
        val ready = VibeHostOverview(version = 7, connected = true, installed = true, project = "p", conversation = "c",
            projects = listOf(VibeProject("p", settings = vibeJson.parseToJsonElement("""{"main":{"model":"test"}}"""))))
        view.accept(view.host, ready)
        view.go(VibeScreen.Chat)
        val key = view.key
        view.editDraft(key, TextFieldValue("한그", TextRange(2), TextRange(1, 2)))
        view.inputDraft(key, TextFieldValue("한글\n", TextRange(3)), enterSends = true)
        assertEquals(command("send", "text" to "한글", "yolo" to false).toString(), client.requests.single())
        val accepted = TextFieldValue("한글", TextRange(2))
        assertEquals(accepted, view.drafts[key])
        assertTrue(view.draftEnter(key, Key.NumPadEnter, enterSends = true))
        view.inputDraft(key, accepted.insertDraft("\n"), enterSends = true)
        assertEquals(1, client.requests.size)
        assertEquals(accepted, view.drafts[key])
        view.accept(view.host, ready.copy(version = 8, ack = "request-1"))
        assertNull(view.drafts[key])
        view.editDraft(key, accepted)
        assertTrue(view.draftEnter(key, Key.NumPadEnter, enterSends = true))
        assertEquals(2, client.requests.size)
        val next = accepted.insertDraft("!")
        view.inputDraft(key, next, enterSends = true)
        view.accept(view.host, ready.copy(version = 9, ack = "request-2"))
        assertEquals(next, view.drafts[key])
    }

    @Test fun vibePrefersTabsAndRejectsLateRequestsAcrossConnectionChanges() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("lab", "Lab", "example.test", username = "test")
            model.modify { it.copy(hosts = listOf(host), preferences = it.preferences.copy(
                vibeMode = true, vibeYolo = true, vibeAuto = listOf(host.id))) }
            model.appVisible.value = true
            val view = model.vibe
            fun selected() = view.sources(model.connections.value, model.hostProbes.value)[host.id]
            model.expandHost(host)
            val probe = created.single()
            assertSame(probe, selected())
            view.bind(probe)
            val ready = VibeHostOverview(version=9, connected=true, installed=true, project="p", conversation="c",
                projects=listOf(VibeProject("p", settings=vibeJson.parseToJsonElement(
                    """{"main":{"agent":"Codex","model":"test","effort":""}}"""))))
            assertTrue(view.receive(probe, null, ready))
            view.host = host.id
            view.go(VibeScreen.Chat)
            val key = view.key
            view.drafts[key] = TextFieldValue("mine")
            view.send()
            val receipt = view.pendingDrafts.getValue(host.id).id
            // A poll issued before send cannot unlock the composer.
            assertFalse(view.receive(probe, ready, ready.copy(version=10)))
            assertTrue(view.overview.busy)
            model.open(host)
            val tab = created.last()
            assertSame(tab, selected())
            assertNull(view.source(host.id))
            val busy = view.overview
            assertFalse(view.receive(probe, busy, ready.copy(ack=receipt)))
            view.bind(tab)
            assertEquals(0L, view.overview.version)
            assertNull(view.pendingDrafts[host.id])
            assertEquals("mine", view.drafts[key]?.text)
            assertEquals(command("snapshot","project" to "p","conversation" to "c"), view.pending)
            // Reused version numbers and receipts from a different tab are unrelated.
            assertTrue(view.receive(tab, view.overview, ready.copy(ack=receipt)))
            view.submitSelection()
            assertEquals(1, tab.requests.size)
            assertContains(tab.requests.single(), "snapshot")
            assertTrue(view.receive(tab, view.overview, ready.copy(version=11)))
            assertEquals("mine", view.drafts[key]?.text)
            model.expireProbes()
            assertEquals(1, probe.closes)
            view.confirm("vibe.delete", command("delete"))
            val prompt = assertNotNull(view.prompt)
            val old = view.overview
            tab.connect()
            assertFalse(view.receive(tab, old, ready))
            view.send()
            view.bind(tab)
            view.pending = null
            assertTrue(view.receive(tab, view.overview, old))
            prompt.confirm("")
            model.appVisible.value = false
            view.send()
            assertFalse(view.receive(tab, old, ready))
            model.appVisible.value = true
            model.modify { it.copy(preferences=it.preferences.copy(vibeMode=false)) }
            view.send()
            model.modify { it.copy(preferences=it.preferences.copy(vibeMode=true)) }
            model.removeConnection(tab)
            view.send()
            assertNull(selected())
            assertEquals(1, tab.requests.size)
            assertEquals(1, probe.requests.size)
            assertEquals("mine", view.drafts[key]?.text)
        }
    }
    @Test fun vibeLostSaveKeepsTheEditAndExpiresOnlyTheIdleProbe() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("lab", "Lab", "example.test", username = "test")
            model.modify { it.copy(hosts = listOf(host), preferences = it.preferences.copy(vibeMode=true, vibeYolo=true)) }
            var now = 0L
            model.clock = { now }
            model.appVisible.value = true
            model.expandHost(host)
            val view = model.vibe
            val probe = created.single()
            view.host = host.id
            view.bind(probe)
            view.go(VibeScreen.Code)
            val doc = VibeDocument(file="file", text="base", revision="original", editable=true)
            val ready = VibeHostOverview(version=1, connected=true, installed=true, project="p",
                detail=VibeDetail(document=doc))
            assertTrue(view.receive(probe, null, ready))
            val buffer = assertNotNull(view.current)
            buffer.editing = true
            buffer.editor.change(TextFieldValue("mine"))
            // A modal takes focus without backgrounding the activity or expiring the probe.
            model.foreground = true
            model.foreground = false
            model.expireProbes()
            assertSame(probe, view.source(host.id))
            view.save(buffer)
            assertTrue(buffer.editor.saving)
            val receipt = assertNotNull(buffer.saving)
            now = 10_000
            model.touchProbe(host.id)
            model.modify { it.copy(preferences=it.preferences.copy(vibeMode=false)) }
            now += 59_999
            model.expireProbes()
            assertEquals(0, probe.closes)
            now++
            model.expireProbes()
            assertEquals(1, probe.closes)
            view.unbind(host.id)
            assertFalse(buffer.editor.saving)
            assertTrue(buffer.editor.dirty)
            assertNotNull(buffer.editor.error)
            assertFalse(view.receive(probe, view.overview, ready.copy(ack=receipt)))
            model.modify { it.copy(preferences=it.preferences.copy(vibeMode=true)) }
            model.expandHost(host)
            val next = created.last()
            view.bind(next)
            val changed = doc.copy(text="external",revision="other")
            assertTrue(view.receive(next, view.overview, ready.copy(ack=receipt,detail=VibeDetail(document=changed))))
            assertSame(buffer, view.current)
            assertEquals(doc, buffer.base)
            assertEquals("mine", buffer.editor.value.text)
            assertEquals(changed, buffer.latest)
            assertTrue(next.requests.isEmpty())
            model.appVisible.value = false
            model.expireProbes()
            assertEquals(1, next.closes)
        }
    }
    @Test fun hostProbesListWithoutTabsAndCloseWhenUnused() = runBlocking {
        withModel { model, created ->
            val hosts = (1..3).map { HostProfile("h$it", "alias$it", "example.test", username = "test", lastSession = "\$9") }
            model.modify { it.copy(hosts = hosts) }
            var now = 0L
            model.clock = { now }
            model.appVisible.value = true
            val (a, b, c) = hosts
            // Expanding a host without a tab lists it through a probe that never attaches.
            model.expandHost(a)
            val probe = created.single()
            assertNull(probe.host.lastSession)
            assertEquals(1, probe.connects)
            assertTrue(model.connections.value.isEmpty())
            assertSame(probe, hostTreeSource(a.id, model.connections.value, null, model.hostProbes.value)?.client)
            // Opening a listed session starts a tab; the tab then lists the host and the probe closes.
            probe.status.value = ConnectionStatus(Phase.Selecting)
            val tab = model.openSession(probe, "\$1") as Connection
            assertEquals("\$1", tab.host.lastSession)
            assertEquals(listOf<ClientConnection>(tab), model.connections.value)
            assertSame(tab, hostTreeSource(a.id, model.connections.value, null, model.hostProbes.value)?.client)
            model.expireProbes()
            assertEquals(1, probe.closes)
            assertNull(model.hostProbes.value[a.id])
            // An idle probe closes and keeps its rows; they still open their session as a tab.
            model.expandHost(b)
            val idle = created.last()
            idle.remote.value = RemoteState(sessions = listOf(RemoteSession("\$2", "work", 0)))
            now += HostProbe.IDLE_MS - 1
            model.expireProbes()
            assertTrue(model.hostProbes.value.getValue(b.id).live)
            now += 1
            model.expireProbes()
            val paused = model.hostProbes.value.getValue(b.id)
            assertFalse(paused.live)
            assertEquals(1, idle.closes)
            assertEquals(listOf("\$2"), paused.remote.sessions.map { it.id })
            assertNull(model.openSession(idle, "\$2"), "a closed probe cannot act")
            val opened = model.openHostSession(b, "\$2") as Connection
            assertEquals("\$2", opened.host.lastSession)
            // Refreshing a paused host lists it again through a new probe.
            model.removeConnection(opened)
            model.refreshHost(b, null)
            assertTrue(model.hostProbes.value.getValue(b.id).live)
            assertNotSame(idle, model.hostProbes.value.getValue(b.id).client)
            // The background closes every probe; collapsing drops it.
            model.expandHost(c)
            model.appVisible.value = false
            model.expireProbes()
            assertTrue(model.hostProbes.value.values.none { it.live })
            model.collapseHost(c.id)
            assertNull(model.hostProbes.value[c.id])
            assertFalse(c.id in model.expandedHosts.value)
            // A host's selected tab lists it before its other tabs.
            model.open(c.copy(lastSession = null))
            val first = created.last()
            model.openHostSession(c, "\$5")
            val second = created.last()
            assertNotSame(first, second)
            assertSame(first, hostTreeSource(c.id, model.connections.value, first, emptyMap())?.client)
            assertSame(second, hostTreeSource(c.id, model.connections.value, null, emptyMap())?.client)
            assertTrue(c.id in model.expandedHosts.value, "a host's first tab expands it")
        }
    }
    @Test fun connectionResourcesAreSharedPerConnectionAndReleasedTogether() = runBlocking {
        withModel { model, created ->
            repeat(2) { model.open(HostProfile("host$it", "alias", "example.test", username = "test")) }
            val (first, second) = created
            // Concurrent first lookups must agree on one connection-owned draft.
            val composers = (1..8).map { async(Dispatchers.Default) { model.composer(first) } }.awaitAll()
            assertTrue(composers.all { it === composers.first() })
            val composer = composers.first()
            val titles = model.connectionTitles(first)
            val shortcuts = model.shortcutInput(first)
            val font = model.terminalFont(first)
            composer.edit(androidx.compose.ui.text.input.TextFieldValue("draft"))
            model.reconcileWorkspace()
            assertSame(composer, model.composer(first)); assertSame(titles, model.connectionTitles(first))
            assertSame(shortcuts, model.shortcutInput(first)); assertSame(font, model.terminalFont(first))
            val kept = model.composer(second)
            assertSame(composer.history, kept.history)
            composer.history.save("one"); composer.history.save("two")
            model.modify { it.copy(preferences = it.preferences.copy(composerHistoryLimit = 1)) }
            assertEquals("two", kept.history.entries.value.single().text)
            model.removeConnection(first)
            assertEquals("two", kept.history.entries.value.single().text)
            assertEquals("", composer.value.value.text, "removal closes the removed connection's draft")
            assertNotSame(composer, model.composer(first)); assertNotSame(titles, model.connectionTitles(first))
            assertNotSame(shortcuts, model.shortcutInput(first)); assertNotSame(font, model.terminalFont(first))
            assertSame(kept, model.composer(second))
            // Titles of a connection that is no longer open are dropped; its other state is not.
            val stale = model.composer(first); val staleTitles = model.connectionTitles(first)
            model.reconcileWorkspace()
            assertSame(stale, model.composer(first))
            assertNotSame(staleTitles, model.connectionTitles(first))
        }
    }
    @Test fun titleUpdatesFollowForegroundAndVisibleGroupsWithoutSurfaceSubscriptions() = runBlocking {
        withModel { model, created ->
            repeat(3) { model.open(HostProfile("host$it", "alias", "example.test", username = "test")) }
            val (first, second, hidden) = created
            // The selected input connection may differ from another visible split group.
            model.selected.value = first
            model.visibleConnections = setOf(first, second)
            assertTrue(created.none { it.titleUpdates })
            model.foreground = true
            assertTrue(first.titleUpdates); assertTrue(second.titleUpdates); assertFalse(hidden.titleUpdates)
            model.visibleConnections = setOf(second, hidden)
            assertFalse(first.titleUpdates); assertTrue(second.titleUpdates); assertTrue(hidden.titleUpdates)
            model.foreground = false
            assertTrue(created.none { it.titleUpdates })
            model.foreground = true
            assertFalse(first.titleUpdates); assertTrue(second.titleUpdates); assertTrue(hidden.titleUpdates)
            model.visibleConnections = emptySet()
            assertTrue(created.none { it.titleUpdates })
        }
    }
    @Test fun sizeClaimsFollowTheLastFocusedShownTabWithItLast() = runBlocking {
        withModel { model, created ->
            repeat(3) { model.open(HostProfile("host$it", "alias", "example.test", username = "test")) }
            val (first, second, third) = created
            val log = mutableListOf<Pair<Connection, Boolean>>()
            created.forEach { client -> client.claimed = { force -> log += client to force } }
            fun claims() = log.toList().also { log.clear() }
            model.selectConnection(first)
            model.visibleConnections = setOf(first, second)
            assertEquals(emptyList(), claims(), "a background app never claims")
            model.foreground = true
            assertEquals(listOf(second to true, first to true), claims(), "activation claims shown tabs, the focused one last")
            // Recomposition and repeated focus reports are not new focus.
            model.visibleConnections = setOf(first, second); model.foreground = true; model.selectConnection(first)
            assertEquals(emptyList(), claims())
            model.selectConnection(second)
            assertEquals(listOf(first to true, second to true), claims(), "moving to another shown group")
            // A tab switch is laid out after the selection: the old tab must not take the size.
            model.selectConnection(third)
            assertEquals(emptyList(), claims())
            model.visibleConnection = first
            assertEquals(emptyList(), claims(), "a stale input connection is not a shown tab")
            model.visibleConnections = setOf(third)
            assertEquals(listOf(third to true), claims())
            model.foreground = false
            model.foreground = true
            assertEquals(listOf(third to true), claims(), "regaining OS focus claims again")
            // Hidden (explorer, modal) terminals wait until they are shown again.
            model.visibleConnection = null; model.visibleConnections = emptySet()
            model.foreground = false; model.foreground = true
            assertEquals(emptyList(), claims())
            model.visibleConnections = setOf(third)
            assertEquals(listOf(third to true), claims())
            // A closed tab never claims, even while the old layout still lists it.
            model.visibleConnections = setOf(first, second, third)
            model.removeConnection(third)
            val after = claims()
            assertTrue(after.isNotEmpty() && after.none { it.first === third } && after.all { it.second })
            assertSame(model.selected.value, after.last().first)
        }
    }
    @Test fun focusClaimsRefusedWhileReconnectingWaitForReadyOnlyWhileStillFocused() = runBlocking {
        withModel { model, created ->
            repeat(2) { model.open(HostProfile("host$it", "alias", "example$it.test", username = "test")) }
            val (first, second) = created
            val log = mutableListOf<Pair<Connection, Boolean>>()
            created.forEach { client -> client.claimed = { force -> log += client to force } }
            fun claims() = log.toList().also { log.clear() }
            model.selectConnection(first)
            model.visibleConnections = setOf(first, second)
            // Opening the app reconnects the selected tab: its foreground claim waits for Ready.
            first.attached = false
            model.foreground = true
            assertEquals(listOf(second to true), claims())
            first.becomeReady()
            assertEquals(listOf(first to true), claims(), "sent once the reconnect is Ready")
            first.becomeReady()
            assertEquals(emptyList(), claims(), "only once")
            // Backgrounded meanwhile: dropped.
            model.foreground = false
            first.attached = false
            model.foreground = true; claims()
            model.foreground = false
            first.becomeReady()
            assertEquals(emptyList(), claims(), "a backgrounded app never claims")
            // A newer focus made another tab the target: the waiting tab is still shown and claims
            // with that focus, but a stale wait from the old focus does not add a claim of its own.
            first.attached = false; second.attached = false
            model.foreground = true
            model.selectConnection(second)
            val waiting = first.waiting
            model.visibleConnections = setOf(second)
            assertNotNull(waiting)
            first.attached = true; waiting.invoke()
            assertEquals(emptyList(), claims(), "a hidden tab never claims")
            second.becomeReady()
            assertEquals(listOf(second to true), claims())
            // A closed tab never claims.
            model.visibleConnections = setOf(first, second)
            model.selectConnection(first)
            assertEquals(listOf(second to true, first to true), claims())
            model.foreground = false; first.attached = false; model.foreground = true
            assertEquals(listOf(second to true), claims())
            val closed = first.waiting
            model.removeConnection(first)
            claims()
            closed?.invoke()
            assertTrue(claims().none { it.first === first })
        }
    }
    @Test fun aShownTabOnTheSelectedTabsServerWindowDoesNotClaim() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("host", "alias", "example.test", username = "test")
            // Two sessions of one profile, and another profile of the same account.
            repeat(2) { model.open(host); created.last().session.value = "\$$it" }
            model.open(HostProfile("other", "alias", "EXAMPLE.test", username = "test"))
            val (first, second, third) = created
            val log = mutableListOf<Connection>()
            created.forEach { client -> client.claimed = { log += client } }
            first.status.value = ConnectionStatus(Phase.Ready, window = "@1")
            second.status.value = ConnectionStatus(Phase.Ready, window = "@2")
            third.status.value = ConnectionStatus(Phase.Ready, window = "@1")
            model.selectConnection(first)
            model.visibleConnections = setOf(first, second, third)
            model.foreground = true
            assertEquals(listOf(second, first), log.toList(), "another profile of the same account shows the same window")
            log.clear()
            model.selectConnection(second)
            assertEquals(listOf(first, third, second), log.toList())
        }
    }
    @Test fun aWaitingClaimOfATabNowOnTheSelectedServerWindowDoesNotFire() = runBlocking {
        withModel { model, created ->
            val host = HostProfile("host", "alias", "example.test", username = "test")
            repeat(2) { model.open(host); created.last().session.value = "\$$it" }
            val (first, second) = created
            val log = mutableListOf<Connection>()
            created.forEach { client -> client.claimed = { log += client } }
            first.status.value = ConnectionStatus(Phase.Ready, window = "@1")
            // The second tab is reconnecting: its window is unknown when the focus claim is built.
            second.status.value = ConnectionStatus(Phase.Reconnecting)
            second.attached = false
            model.selectConnection(first)
            model.visibleConnections = setOf(first, second)
            model.foreground = true
            assertEquals(listOf(first), log.toList())
            assertNotNull(second.waiting)
            log.clear()
            // At Ready it shows the selected tab's window and must not race the selected claim.
            second.status.value = ConnectionStatus(Phase.Ready, window = "@1")
            second.becomeReady()
            assertEquals(emptyList(), log.toList())
            // On another window it still claims.
            model.foreground = false; second.attached = false
            second.status.value = ConnectionStatus(Phase.Reconnecting)
            model.foreground = true; log.clear()
            second.status.value = ConnectionStatus(Phase.Ready, window = "@2")
            second.becomeReady()
            assertEquals(listOf(second), log.toList())
        }
    }
    internal class Connection(override val host: HostProfile) : ClientConnection {
        val requests = mutableListOf<String>()
        override fun vibeRequest(version: Long, command: String): String {
            requests += command
            return "request-${requests.size}"
        }
        var titleUpdates = false
        var claimed: (Boolean) -> Unit = {}
        // A connection that is not attached yet keeps the focus claim for its next Ready state.
        var attached = true
        var waiting: (() -> Unit)? = null
        override fun claimSize(force: Boolean, deferred: (() -> Unit)?) {
            if (attached) { claimed(force); if (force) waiting = null } else if (force) waiting = deferred
        }
        fun becomeReady() { attached = true; waiting.also { waiting = null }?.invoke() }
        override fun setTitleUpdatesEnabled(enabled: Boolean) { titleUpdates = enabled }
        override val agents = MutableStateFlow(AgentSnapshot())
        override val sessionListing = MutableStateFlow<SessionListing?>(null)
        override var sessionListFloor = 0L
        override var generation = 0L
        override val refreshing = MutableStateFlow(false)
        override val status = MutableStateFlow(ConnectionStatus())
        override val remote = MutableStateFlow(RemoteState())
        override val session = MutableStateFlow<String?>(null)
        override val pane = MutableStateFlow<String?>(null)
        override val trustRequest = MutableStateFlow<UnknownHostKey?>(null)
        override val notice = MutableStateFlow<String?>(null)
        override val inputNotice = SnackbarState()
        override val tmuxProblem = MutableStateFlow<TmuxProblem?>(null)
        val targets = mutableListOf<List<String?>>()
        var connects = 0; var closes = 0
        override fun connect() { generation++; connects++; status.value = ConnectionStatus(Phase.Connecting) }
        override fun selectTarget(session: String, window: String?, pane: String?) { targets += listOf(session, window, pane) }
        override fun trust() {}
        override fun selectSession(id: String) {}
        override fun selectPane(id: String) {}
        var preset: suspend (String, String) -> String? = { _, _ -> null }
        override suspend fun openPreset(name: String, directory: String, expectedGeneration: Long) = preset(name, directory)
        override fun createSession(name: String) {}
        val creations = mutableListOf<Pair<String, (String) -> Unit>>()
        override fun createSession(name: String, created: (String) -> Unit) { creations += name to created }
        override fun manage(command: TmuxCommand) {}
        override fun refresh() {}
        override fun input(bytes: ByteArray) { error("navigation cannot send input") }
        override fun bindSurface(value: TerminalSurface?) {}
        override fun unbindSurface(expected: TerminalSurface) {}
        override fun resize(value: Size) {}
        override fun restore() {}
        override fun disconnect() { generation++; status.value = ConnectionStatus() }
        override fun close() { closes++; disconnect() }
    }
}
