package kim.jujin.dglc

import android.graphics.Rect
import android.view.accessibility.AccessibilityNodeInfo
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import kim.jujin.dglc.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.*
import org.junit.Test

/** Real Compose semantics and geometry with isolated, deterministic connections. */
class AndroidHierarchyTest {
    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private class Connection(alias: String) : ClientConnection {
        override val host = HostProfile("same-host", alias, "example.test", username = "test")
        override val refreshing = MutableStateFlow(false)
        override val status = MutableStateFlow(ConnectionStatus(Phase.Ready))
        override val remote = MutableStateFlow(RemoteState(
            listOf(RemoteSession("$1", "개발", 1)),
            listOf(RemoteWindow("@1", "$1", "편집", true, "layout", 3)),
            listOf(RemotePane("%1", "@1", 80, 24, true, "", "sh", "작업"))))
        override val session = MutableStateFlow<String?>("$1")
        override val pane = MutableStateFlow<String?>("%1")
        override val trustRequest = MutableStateFlow<UnknownHostKey?>(null)
        override val notice = MutableStateFlow<String?>(null)
        override val inputNotice = SnackbarState()
        override val tmuxProblem = MutableStateFlow<TmuxProblem?>(null)
        override val agents = MutableStateFlow(AgentSnapshot())
        var connects = 0; var disconnects = 0
        val targets = mutableListOf<List<String?>>()
        val writes = mutableListOf<ByteArray>()
        val commands = mutableListOf<TmuxCommand>()
        var surface: TerminalSurface? = null
        override fun captureInputTarget() = InputTarget(1, session.value, pane.value!!)
        override fun selectTarget(session: String, window: String?, pane: String?) { targets += listOf(session, window, pane) }
        override fun connect() { connects++ }
        override fun disconnect() { disconnects++ }
        override fun input(bytes: ByteArray) { writes += bytes }
        override fun manage(command: TmuxCommand) { commands += command }
        override fun trust() {}
        override fun selectSession(id: String) {}
        override fun selectPane(id: String) {}
        override fun createSession(name: String) {}
        override fun refresh() {}
        override fun bindSurface(value: TerminalSurface?) { surface = value }
        override fun unbindSurface(expected: TerminalSurface) { if (surface === expected) surface = null }
        override fun resize(value: Size) {}
        override fun restore() {}
        override fun close() {}
    }
    @Test fun compactRowsExpansionPanelDetailsAndSelectedHostActions() = runBlocking<Unit> {
        val first = Connection("연결 하나"); val second = Connection("연결 둘")
        fun observation(run: String, pane: String, agent: String, kind: String): AgentObservation {
            val e = AgentEvent(run, 1, "server", run, "parent", "$1", "@1", pane, agent, kind, "Test", System.currentTimeMillis())
            val phase = when (kind) { "Question" -> "question"; "Error" -> "error"; else -> "idle" }
            return AgentObservation(e.session, e.window, e.pane, run, e.actor, agent, e, phase = phase, phase_seq = e.seq)
        }
        fun freshAgents() { first.agents.value = AgentSnapshot(server = "server", valid = true, observed_at = System.currentTimeMillis(), observations = listOf(
            observation("one", "%1", "Claude", "Question"), observation("two", "%1", "Claude", "Response"), observation("other", "%2", "Codex", "Error"))) }
        lateinit var app: AppModel; lateinit var previous: LocalState
        var oldConnections = emptyList<ClientConnection>(); var oldSelected: ClientConnection? = null
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            fun terminalBounds(): Rect {
                lateinit var rect: Rect
                scenario.onActivity {
                    val view = (first.surface as kim.jujin.dglc.ui.AndroidTerminal).view
                    val location = IntArray(2); view.getLocationOnScreen(location)
                    rect = Rect(location[0], location[1], location[0] + view.width, location[1] + view.height)
                }
                return rect
            }
            try {
                scenario.onActivity {
                    app = (it.application as DglApplication).connections().app
                    previous = app.local.value; oldConnections = app.connections.value; oldSelected = app.selected.value
                    app.modify { state -> state.copy(preferences = state.preferences.copy(language = "ko", theme = "light", showAllHierarchy = false,
                        mobilePaneToolbarVisible = false, agentStatus = AgentStatusSettings())) }
                    app.connections.value = listOf(first, second); app.selected.value = first
                }
                await("연결 하나 · 개발")
                assertNull(node("현재 세션: 개발"))
                fun assertRightEdge(button: AccessibilityNodeInfo) = assertEquals(terminalBounds().right, bounds(button).right)
                assertRightEdge(await("tmux 관리"))
                val process = AgentObservation("$1", "@1", "%1", "cli", "parent", "Claude")
                suspend fun checkChip(observation: AgentObservation) {
                    scenario.onActivity {
                        first.agents.value = AgentSnapshot(server = "server", valid = true, observed_at = System.currentTimeMillis(),
                            observations = listOf(observation), foreground_runs = mapOf("%1" to observation.run))
                    }
                    val prefix = "에이전트 상태 자세히 · Claude" + observation.status?.model?.name?.let { " · $it" }.orEmpty()
                    val button = awaitPrefix(prefix)
                    assertTrue(button.isClickable)
                    assertNull(find(button) { !it.text.isNullOrBlank() })
                    assertEquals(bounds(button).height(), bounds(button).width())
                    assertRightEdge(await("tmux 관리"))
                }
                scenario.onActivity {
                    first.agents.value = AgentSnapshot(server = "server", valid = true, observed_at = System.currentTimeMillis(),
                        observations = listOf(process))
                }
                instrumentation.uiAutomation.waitForIdle(100, 5000)
                instrumentation.uiAutomation.clearCache()
                assertNull(find(instrumentation.uiAutomation.rootInActiveWindow) { it.contentDescription?.startsWith("에이전트 상태 자세히") == true })
                val claude = process.copy(status = AgentStatus(at = System.currentTimeMillis(), model = ModelInfo(name = "긴 모델 이름 ".repeat(6).trim())))
                checkChip(claude)
                // Both connections poll the same tmux server. Only the selected tab owns the header.
                scenario.onActivity {
                    second.session.value = "$2"
                    second.pane.value = "%2"
                    second.remote.value = RemoteState(
                        listOf(RemoteSession("$2", "검토", 1)), listOf(RemoteWindow("@2", "$2", "셸", true, "layout", 0)),
                        listOf(RemotePane("%2", "@2", 80, 24, true, "", "sh", "셸")))
                    second.agents.value = first.agents.value
                }
                click("연결 둘 · 검토")
                await("현재 호스트 연결 둘 연결 메뉴")
                instrumentation.uiAutomation.waitForIdle(100, 5000)
                instrumentation.uiAutomation.clearCache()
                assertNull(find(instrumentation.uiAutomation.rootInActiveWindow) { it.contentDescription?.startsWith("에이전트 상태 자세히") == true })
                scenario.onActivity {
                    val codex = AgentObservation("$2", "@2", "%2", "other-session", "parent", "Codex",
                        status = AgentStatus(at = System.currentTimeMillis(), model = ModelInfo(name = "검토 모델")))
                    val poll = first.agents.value.copy(observed_at = System.currentTimeMillis(), observations = listOf(claude, codex),
                        foreground_runs = mapOf("%1" to claude.run, "%2" to codex.run))
                    first.agents.value = poll
                    second.agents.value = poll
                }
                val codexChip = awaitPrefix("에이전트 상태 자세히 · Codex · 검토 모델")
                clickNode(codexChip)
                await("Codex")
                assertNull(node("Claude"))
                assertNull(node(t("agent.phase.unknown")))
                assertNull(node(t("agent_status.field.usage")))
                click("닫기")
                // A shell in the active pane has no status chip for the other pane's Codex.
                scenario.onActivity {
                    second.remote.value = second.remote.value.copy(panes = second.remote.value.panes.map { it.copy(active = false) } +
                        RemotePane("%3", "@2", 80, 24, true, "", "sh", "셸"))
                    second.pane.value = "%3"
                    second.agents.value = second.agents.value.copy(observed_at = System.currentTimeMillis())
                }
                instrumentation.waitForIdleSync()
                instrumentation.uiAutomation.waitForIdle(100, 5000)
                instrumentation.uiAutomation.clearCache()
                assertNull(find(instrumentation.uiAutomation.rootInActiveWindow) { it.contentDescription?.startsWith(t("agent_status.open_details")) == true })
                scenario.onActivity { first.agents.value = first.agents.value.copy(observed_at = System.currentTimeMillis()) }
                click("연결 하나 · 개발")
                awaitPrefix("에이전트 상태 자세히 · Claude")
                click("호스트")
                click("tmux 관리")
                val compact = "개발\n3: 편집 · 작업\n패널 1개"
                await(compact)
                await("창 에이전트 상태 · Claude")
                assertNull(node("$compact 펼치기"))
                click("$compact 메뉴")
                listOf("창 만들기…", "세션 이름 변경…", "세션 삭제…", "창 이름 변경…", "창 삭제…").forEach { await(it) }
                instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
                await(compact)
                scenario.onActivity { freshAgents() }
                val badge = awaitPrefix("창 에이전트 상태 · Claude · 답변 대기")
                val density = instrumentation.targetContext.resources.displayMetrics.density
                assertTrue(bounds(badge).width() >= (48 * density).toInt() - 1)
                assertTrue(bounds(badge).height() >= (48 * density).toInt() - 1)
                assertTrue(bounds(await(compact)).right <= bounds(await("$compact 메뉴")).left)
                assertTrue(bounds(await("$compact 메뉴")).right <= bounds(badge).left)
                clickNode(badge)
                await(tr("agent.diagnostics_ids", "$1", "@1", "%1"))
                assertEquals(3, first.agents.value.panelState("@1", first.agentEndpoint, emptyList(), System.currentTimeMillis()).observations.size)
                // Large system fonts put the third observation below the dialog viewport.
                withTimeout(5000) {
                    while (true) {
                        instrumentation.uiAutomation.clearCache()
                        val root = instrumentation.uiAutomation.rootInActiveWindow
                        if (find(root) { it.text?.contains("Codex") == true } != null) break
                        find(root) { it.isScrollable }?.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD)
                        delay(30)
                    }
                }
                assertNotNull(node("패널로 이동"))
                click("닫기"); await(compact)
                scenario.onActivity { app.modify { it.copy(preferences = it.preferences.copy(showAllHierarchy = true, theme = "dark")) } }
                var session = "개발\n작업\n창 1개 · 패널 1개"; var window = "편집\n작업\n창 3 · 패널 1개"; val pane = "작업\nsh · 80×24"
                click("$session 펼치기")
                await(window)
                val sx = bounds(await(session)).left; val wx = bounds(await(window)).left
                assertTrue(kotlin.math.abs((20 * density).toInt() - (wx - sx)) <= 1)
                assertNull(node(pane)); assertNull(node("$window 펼치기"))
                suspend fun geometry() = listOf(bounds(await(session)), bounds(await(window)), terminalBounds())
                val beforeRestore = geometry()
                assertTrue(beforeRestore.last().width() > 0 && beforeRestore.last().height() > 0)
                for (phase in listOf(Phase.Restoring, Phase.Ready, Phase.Restoring, Phase.Ready)) {
                    scenario.onActivity { first.status.value = ConnectionStatus(phase) }
                    instrumentation.waitForIdleSync()
                    instrumentation.uiAutomation.waitForIdle(100, 5000)
                    assertEquals("Restoration must preserve expanded rows and terminal bounds: $phase", beforeRestore, geometry())
                    assertNull(node("목록 대기 중"))
                }
                scenario.onActivity { first.remote.value = first.remote.value.copy(panes = first.remote.value.panes.map { it.copy(title = "갱신 제목") }) }
                session = "개발\n갱신 제목\n창 1개 · 패널 1개"
                window = "편집\n갱신 제목\n창 3 · 패널 1개"
                instrumentation.waitForIdleSync()
                await(window)
                scenario.onActivity { app.modify { it.copy(preferences = it.preferences.copy(showAllHierarchy = false)) } }
                await("개발\n3: 편집 · 갱신 제목\n패널 1개")
                scenario.onActivity { app.modify { it.copy(preferences = it.preferences.copy(showAllHierarchy = true)) } }
                await(window)
                assertTrue(first.targets.isEmpty()); assertTrue(first.writes.isEmpty()); assertTrue(first.commands.isEmpty())
                scenario.onActivity { app.modify { it.copy(preferences = it.preferences.copy(showAllHierarchy = false)) } }
                click("개발\n3: 편집 · 갱신 제목\n패널 1개")
                assertEquals(listOf(listOf("$1", "@1", null)), first.targets)
                click("터미널로 돌아가기")
                // Check the unobscured terminal too: the fixed progress slot must not shift it.
                val visibleTerminal = terminalBounds()
                for (phase in listOf(Phase.Restoring, Phase.Ready)) {
                    scenario.onActivity { first.status.value = ConnectionStatus(phase) }
                    instrumentation.waitForIdleSync()
                    instrumentation.uiAutomation.waitForIdle(100, 5000)
                    assertEquals(visibleTerminal, terminalBounds())
                }
                click("현재 호스트 연결 하나 연결 메뉴"); click("재접속")
                assertEquals(1, first.connects); assertEquals(0, second.connects)
                scenario.onActivity { app.selected.value = second }
                click("현재 호스트 연결 둘 연결 메뉴"); click("연결 종료")
                assertEquals(1, second.disconnects); assertEquals(0, first.disconnects)
                assertTrue(first.writes.isEmpty()); assertTrue(second.writes.isEmpty())
            } finally {
                scenario.onActivity { app.connections.value = oldConnections; app.selected.value = oldSelected; app.update(previous) }
            }
        }
    }
    @Test fun dragResizesTheForegroundAgentPanel() = runBlocking<Unit> {
        val client = Connection("검증 호스트")
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var app: AppModel
            lateinit var previous: LocalState
            var connections = emptyList<ClientConnection>()
            var selected: ClientConnection? = null
            var wide = false
            scenario.onActivity {
                app = (it.application as DglApplication).connections().app
                previous = app.local.value; connections = app.connections.value; selected = app.selected.value
                wide = it.resources.configuration.screenWidthDp >= 840
                app.modify { state -> state.copy(preferences = state.preferences.copy(language = "ko", agentStatus = AgentStatusSettings())) }
                val now = System.currentTimeMillis()
                val claude = AgentObservation("$1", "@1", "%1", "current", "parent", "Claude", phase = "idle")
                val old = claude.copy(run = "older", status = AgentStatus(at = now - 7_200_000, model = ModelInfo(name = "old-model")))
                client.agents.value = AgentSnapshot(valid = true, observed_at = now, observations = listOf(old, claude),
                    foreground_runs = mapOf("%1" to claude.run))
                app.connections.value = listOf(client); app.selected.value = client
            }
            try {
                if (!wide) click("호스트")
                val label = t("agent_status.resize_panel")
                val divider = bounds(await(label))
                assertNull(node("old-model"))
                val x = divider.centerX()
                val y = divider.centerY()
                val delta = (72 * instrumentation.targetContext.resources.displayMetrics.density).toInt()
                val swipe = instrumentation.uiAutomation.executeShellCommand("input swipe $x $y $x ${y - delta} 350")
                android.os.ParcelFileDescriptor.AutoCloseInputStream(swipe).use { it.readBytes() }
                withTimeout(5000) {
                    while (bounds(await(label)).top >= divider.top - delta / 3) delay(30)
                }
                assertNotNull(app.local.value.preferences.agentStatus.sidebarHeightPercent)
                assertTrue(client.writes.isEmpty())
            } finally {
                scenario.onActivity { app.connections.value = connections; app.selected.value = selected; app.update(previous) }
            }
        }
    }
    private fun find(root: AccessibilityNodeInfo?, predicate: (AccessibilityNodeInfo) -> Boolean): AccessibilityNodeInfo? {
        if (root == null) return null
        if (predicate(root)) return root
        for (i in 0 until root.childCount) find(root.getChild(i), predicate)?.let { return it }
        return null
    }
    private fun count(root: AccessibilityNodeInfo?, predicate: (AccessibilityNodeInfo) -> Boolean): Int =
        if (root == null) 0 else (if (predicate(root)) 1 else 0) + (0 until root.childCount).sumOf { count(root.getChild(it), predicate) }
    private fun node(text: String): AccessibilityNodeInfo? {
        instrumentation.uiAutomation.clearCache()
        return find(instrumentation.uiAutomation.rootInActiveWindow) { it.text?.toString() == text || it.contentDescription?.toString() == text }
    }
    private suspend fun await(text: String): AccessibilityNodeInfo = try { withTimeout(5000) {
        while (true) { node(text)?.let { return@withTimeout it }; delay(30) }; error("unreachable")
    } } catch (e: TimeoutCancellationException) { instrumentation.uiAutomation.takeScreenshot()?.let { bitmap -> java.io.File(instrumentation.targetContext.cacheDir, "hierarchy-failure.png").outputStream().use { bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) } }; throw AssertionError("Missing node: $text; tree=" + dump(instrumentation.uiAutomation.rootInActiveWindow), e) }
    private fun dump(root: AccessibilityNodeInfo?): String = if (root == null) "" else "[${root.text}|${root.contentDescription}|${bounds(root)}|click=${root.isClickable}]" + (0 until root.childCount).joinToString { dump(root.getChild(it)) }

    private suspend fun awaitPrefix(text: String): AccessibilityNodeInfo = withTimeout(5000) {
        while (true) { instrumentation.uiAutomation.clearCache(); find(instrumentation.uiAutomation.rootInActiveWindow) { it.contentDescription?.startsWith(text) == true }?.let { return@withTimeout it }; delay(30) }; error("unreachable")
    }
    private fun bounds(node: AccessibilityNodeInfo) = Rect().also { node.getBoundsInScreen(it) }
    private fun clickNode(node: AccessibilityNodeInfo) {
        var target: AccessibilityNodeInfo? = node
        while (target != null && !target.isClickable) target = target.parent
        assertTrue(target?.performAction(AccessibilityNodeInfo.ACTION_CLICK) == true)
        instrumentation.waitForIdleSync()
    }
    private suspend fun click(text: String) = clickNode(await(text))
}
