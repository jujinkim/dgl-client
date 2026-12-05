package kim.jujin.dglc

import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.CliLaunchRequest
import kim.jujin.dglc.ui.CliMenuPlacement
import kim.jujin.dglc.ui.cliMenuPosition
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import kotlinx.coroutines.flow.MutableStateFlow
import kotlin.test.*
import kotlinx.serialization.json.*
import kim.jujin.dglc.storage.LocalRepository
import java.nio.file.Files

class CliLauncherTest {
    private class RecordingConnection : ClientConnection {
        val writes = mutableListOf<ByteArray>()
        override val agents = MutableStateFlow(AgentSnapshot())
        var inputTarget = InputTarget(1, "\$1", "connection:1:pane:1")
        override fun captureInputTarget() = inputTarget
        override val host = HostProfile("launcher", "launcher", "example.test", username = "test")
        override val refreshing = MutableStateFlow(false)
        override val status = MutableStateFlow(ConnectionStatus(Phase.Ready))
        override val remote = MutableStateFlow(RemoteState())
        override val session = MutableStateFlow<String?>("\$1")
        override val pane = MutableStateFlow<String?>("%1")
        override val trustRequest = MutableStateFlow<UnknownHostKey?>(null)
        override val notice = MutableStateFlow<String?>(null)
        override val inputNotice = SnackbarState()
        override val tmuxProblem = MutableStateFlow<TmuxProblem?>(null)
        val encoded = mutableListOf<TerminalModifiers>()
        override fun encodeKeyboard(key: String, text: String?, modifiers: TerminalModifiers, applicationCursor: Boolean): ByteArray? {
            encoded += modifiers
            return if (modifiers.control && text == "한") null else byteArrayOf(3)
        }
        override fun input(bytes: ByteArray) { writes += bytes }
        override fun connect() {}
        override fun trust() {}
        override fun selectTarget(session: String, window: String?, pane: String?) {}
        override fun selectSession(id: String) {}
        override fun selectPane(id: String) {}
        override fun createSession(name: String) {}
        override fun manage(command: TmuxCommand) {}
        override fun refresh() {}
        override fun bindSurface(value: TerminalSurface?) {}
        override fun unbindSurface(expected: TerminalSurface) {}
        override fun resize(value: Size) {}
        override fun restore() {}
        override fun disconnect() {}
        override fun close() {}
    }

    @Test fun menuPlacementKeepsTheLauncherAboveAndFlipsSelectionMenusInsideTheOverlay() {
        val menu = IntSize(100, 40)
        fun place(placement: CliMenuPlacement, anchor: Rect) = cliMenuPosition(placement, anchor, menu, 400, 600, 8)
        // The launcher ends at its anchor's right edge, directly above it, whatever space is below.
        assertEquals(IntOffset(150, 160), place(CliMenuPlacement.AboveEnd, Rect(200f, 200f, 250f, 240f)))
        assertEquals(IntOffset(0, 0), place(CliMenuPlacement.AboveEnd, Rect(10f, 40f, 60f, 80f)))
        // A selection menu is centered above the selection, below it near the top, and clamped.
        assertEquals(IntOffset(100, 152), place(CliMenuPlacement.AroundCenter, Rect(100f, 200f, 200f, 220f)))
        assertEquals(IntOffset(0, 48), place(CliMenuPlacement.AroundCenter, Rect(0f, 0f, 20f, 40f)))
        assertEquals(IntOffset(300, 0), place(CliMenuPlacement.AroundCenter, Rect(380f, 0f, 400f, 600f)))
        assertEquals(IntOffset(150, 520), place(CliMenuPlacement.AroundCenter, Rect(150f, 568f, 250f, 600f)))
    }

    @Test fun modifiersToggleUnionConsumeAndRejectUnsupportedWithoutReplay() {
        val client = RecordingConnection()
        val input = ShortcutInput(client)
        input.toggle(TerminalShortcut.Ctrl); input.toggle(TerminalShortcut.Alt)
        input.encode("c", "c", TerminalModifiers(shift = true), false)
        assertEquals(TerminalModifiers(true, true, true), client.encoded.last())
        assertEquals(TerminalModifiers(), input.modifiers.value)
        input.toggle(TerminalShortcut.Shift)
        client.status.value = ConnectionStatus(Phase.Restoring, resizing = true)
        input.sync()
        assertTrue(input.modifiers.value.shift, "viewport changes retain the pending modifier")
        client.status.value = ConnectionStatus(Phase.Ready)
        input.sync()
        assertTrue(input.modifiers.value.shift)
        input.toggle(TerminalShortcut.Shift)
        assertEquals(TerminalModifiers(), input.modifiers.value)
        input.toggle(TerminalShortcut.Ctrl)
        assertNull(input.encode("text", "한", TerminalModifiers(), false))
        assertEquals(SnackbarDuration.Short, client.inputNotice.current.value!!.duration)
        assertNull(client.notice.value)
        assertTrue(input.modifiers.value.control)
        client.input(byteArrayOf(1)) // volume macro/paste/CLI bypass the keyboard encoder
        assertTrue(input.modifiers.value.control)
        input.encode("c", "c", TerminalModifiers(), false)
        assertEquals(TerminalModifiers(), input.modifiers.value)
        assertEquals(2, client.encoded.count { it.control && !it.alt })
    }

    @Test fun targetChangesRecoveryAndModalClearsCannotLeakModifiers() {
        val client = RecordingConnection()
        val input = ShortcutInput(client)
        for (change in 0..4) {
            input.toggle(TerminalShortcut.Ctrl)
            when (change) {
                0 -> client.inputTarget = client.inputTarget.copy(epoch = 2)
                1 -> client.pane.value = "%2"
                2 -> client.session.value = "$2"
                3 -> client.status.value = ConnectionStatus(Phase.Restoring)
                4 -> input.clear()
            }
            input.sync()
            assertEquals(TerminalModifiers(), input.modifiers.value)
            client.status.value = ConnectionStatus(Phase.Ready)
        }
        assertTrue(client.writes.isEmpty())
    }

    @Test fun configuredLaunchCombinesOptionsAndRejectsInvalidValues() {
        val fixture = Json.parseToJsonElement(javaClass.getResource("/launcher-options.json")!!.readText()).jsonObject
        val json = Json { ignoreUnknownKeys = true }
        val config = json.decodeFromJsonElement(AgentLaunch.serializer(), fixture)
        val client = RecordingConnection()
        assertFalse(config.bypassChecked) // Existing settings have no checkbox field.
        for ((checked, key) in listOf(false to "normal", true to "withBypass")) {
            assertTrue(CliLaunchRequest(client).send(LaunchAgent.Claude, client, true, config.copy(bypassChecked = checked)))
            assertEquals(fixture.getValue(key).jsonPrimitive.content, client.writes.last().decodeToString())
        }
        for (raw in listOf("=1", "9BAD=1", "BAD NAME=1", "NOVALUE", "A=a\rb", "A=\n", "A=\u001b", "A=\u0085", "A=\u2028")) {
            val opt = LaunchOption("test", "", OptionKind.Environment, raw, true)
            assertFalse(opt.valid)
            assertFalse(CliLaunchRequest(client).send(LaunchAgent.Claude, client, true, config.copy(options = listOf(opt))))
        }
        assertFalse(CliLaunchRequest(client).send(LaunchAgent.Claude, client, true, config.copy(bypassChecked = true, bypass = "a\rb")))
        assertEquals(2, client.writes.size)
    }

    @Test fun checkedOptionsAndDefaultDeletionSurviveSettingsReload() {
        val dir = Files.createTempDirectory("dgl-launch-options").toFile()
        try {
            val repo = LocalRepository(dir)
            val agent = LaunchAgent.Claude
            val first = repo.read()
            val initial = first.preferences.launchFor(agent)
            assertEquals(listOf("Code Mode", "Worktree"), initial.options.map { it.name })
            assertTrue(initial.options.none { it.checked })
            assertFalse(initial.bypassChecked)
            val checked = initial.copy(bypassChecked = true, options = initial.options.map { it.copy(checked = true) })
            repo.save(first.copy(preferences = first.preferences.updateLaunch(agent) { checked }))
            val reloaded = LocalRepository(dir).read()
            assertEquals("CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1 claude --dangerously-skip-permissions --worktree\r",
                reloaded.preferences.launchFor(agent).command(agent))
            repo.save(reloaded.copy(preferences = reloaded.preferences.updateLaunch(agent) { it.copy(options = emptyList()) }))
            assertTrue(LocalRepository(dir).read().preferences.launchFor(agent).options.isEmpty())

            dir.resolve("settings.json").writeText("""{"preferences":{"agentLaunch":{
                "Claude":{"bypass":"--custom","options":[]},
                "Codex":{"bypass":"--yolo","bypassChecked":true,"options":[]},
                "Grok":{"bypass":"","options":[{"name":"Named","value":"-w feature","checked":true}]}
            }}}""")
            val migrated = repo.read()
            assertEquals(listOf("Worktree"), migrated.preferences.launchFor(agent).options.map { it.name })
            assertEquals("codex --yolo\r", migrated.preferences.launchFor(LaunchAgent.Codex).command(LaunchAgent.Codex))
            assertEquals(listOf("Named"), migrated.preferences.launchFor(LaunchAgent.Grok).options.map { it.name })
            repo.save(migrated)
            assertEquals(migrated, repo.read())
        } finally { dir.deleteRecursively() }
    }

    @Test fun exactCommandsOnceForActiveShellAndPane() {
        val expected = mapOf(
            LaunchAgent.Claude to listOf("claude\r", "claude --dangerously-skip-permissions\r"),
            LaunchAgent.Codex to listOf("codex\r", "codex --yolo\r"),
            LaunchAgent.Agy to listOf("agy\r", "agy --dangerously-skip-permissions\r"),
            LaunchAgent.Grok to listOf("grok\r", "grok --always-approve\r"),
        )
        for (phase in listOf(Phase.Ready, Phase.Shell)) {
            val first = RecordingConnection()
            val second = RecordingConnection().apply { status.value = ConnectionStatus(phase) }
            for (agent in LaunchAgent.entries) {
                for ((checked, wire) in listOf(false, true).zip(expected.getValue(agent))) {
                    val config = agent.defaults().copy(bypassChecked = checked)
                    val request = CliLaunchRequest(second)
                    assertTrue(request.send(agent, second, true, config))
                    assertFalse(request.send(agent, second, true, config))
                    assertContentEquals(wire.encodeToByteArray(), second.writes.last())
                }
            }
            assertEquals(8, second.writes.size)
            assertTrue(first.writes.isEmpty())
            for (agent in LaunchAgent.entries) {
                val config = agent.defaults()
                val worktree = config.options.singleOrNull { it.value == "--worktree" }
                if (agent == LaunchAgent.Agy) {
                    assertNull(worktree)
                } else {
                    assertEquals(OptionKind.Argument, assertNotNull(worktree).kind)
                    val selected = config.copy(options = config.options.map { it.copy(checked = it == worktree) })
                    assertTrue(CliLaunchRequest(second).send(agent, second, true, selected))
                    assertEquals("${agent.executable} --worktree\r", second.writes.last().decodeToString())
                }
            }
        }
    }

    @Test fun targetChangesAndUnavailableInputNeverSendOrReplay() {
        for (command in LaunchAgent.entries) {
            for (phase in Phase.entries.filter { it !in listOf(Phase.Ready, Phase.Shell) }) {
                val client = RecordingConnection().apply { status.value = ConnectionStatus(phase) }
                val request = CliLaunchRequest(client)
                assertFalse(request.send(command, client, true))
                client.status.value = ConnectionStatus(Phase.Ready)
                assertFalse(request.send(command, client, true))
                assertTrue(client.writes.isEmpty())
            }
            for (change in 0..6) {
                val first = RecordingConnection()
                val second = RecordingConnection()
                val request = CliLaunchRequest(first)
                when (change) {
                    0 -> first.pane.value = "%2"
                    1 -> first.session.value = "\$2"
                    2 -> first.status.value = ConnectionStatus(Phase.Restoring)
                    5 -> first.inputTarget = first.inputTarget.copy(epoch = 2)
                    6 -> first.inputTarget = first.inputTarget.copy(identity = "connection:1:pane:2")
                }
                assertFalse(request.send(command, if (change == 3) second else first, change != 4))
                assertTrue(first.writes.isEmpty())
                assertTrue(second.writes.isEmpty())
            }
        }
    }

    @Test fun runningCliInTheInputPaneBlocksLaunchUntilItLeaves() {
        val now = System.currentTimeMillis()
        val claude = AgentObservation("\$1", "@1", "%1", "run", "parent", "Claude")
        for (command in LaunchAgent.entries) {
            val client = RecordingConnection()
            client.agents.value = AgentSnapshot(valid = true, observed_at = now, observations = listOf(claude))
            assertEquals("Claude", client.agents.value.agentInPane("%1", now))
            assertFalse(CliLaunchRequest(client).send(command, client, true))
            assertTrue(client.writes.isEmpty())
            // An event gap leaves the process observation, so the launch stays blocked.
            client.agents.value = client.agents.value.copy(gap = true)
            assertFalse(CliLaunchRequest(client).send(command, client, true))
            assertTrue(client.writes.isEmpty())
            // Another pane's CLI, a stale poll, or an exited CLI does not block the input pane.
            for (snapshot in listOf(
                AgentSnapshot(valid = true, observed_at = now, observations = listOf(claude.copy(pane = "%2"))),
                AgentSnapshot(valid = true, observed_at = now - 10_000, observations = listOf(claude)),
                AgentSnapshot(valid = false, observed_at = now, observations = listOf(claude)),
                AgentSnapshot(valid = true, observed_at = now),
            )) {
                client.agents.value = snapshot
                assertTrue(CliLaunchRequest(client).send(command, client, true))
            }
            assertEquals(4, client.writes.size)
        }
    }

    @Test fun scrollAssistPanesComeFromFreshObservationsOrCurrentCommand() {
        val now = System.currentTimeMillis()
        val panes = listOf(RemotePane("%1", "@1", 80, 24, true, "", "zsh"), RemotePane("%2", "@1", 80, 24, false, "", "/usr/bin/codex"),
            RemotePane("%3", "@1", 80, 24, false, "", "less"))
        val codex = AgentObservation("\$1", "@1", "%3", "run", "parent", "Codex")
        assertEquals(setOf("%2"), AgentSnapshot().cliPanes(panes, now))
        assertEquals(setOf("%2", "%3"), AgentSnapshot(valid = true, observed_at = now, observations = listOf(codex)).cliPanes(panes, now))
        assertEquals(setOf("%2"), AgentSnapshot(valid = true, observed_at = now - 10_000, observations = listOf(codex)).cliPanes(panes, now))
        assertEquals(listOf("Codex", "Claude", "Agy", "Grok", null), listOf("codex", "claude", "agy", "/opt/grok", "node").map(::agentForCommand))
    }

    @Test fun viewportRestorationRetainsRequestsButRecoveryAndChangedTargetsRejectThem() {
        val ready = ConnectionStatus(Phase.Ready)
        val resizing = ConnectionStatus(Phase.Restoring, resizing = true)
        for ((before, after) in listOf(ready to resizing, resizing to ready, resizing to resizing)) {
            val client = RecordingConnection().apply { status.value = before }
            val request = CliLaunchRequest(client)
            client.status.value = after
            assertTrue(request.send(LaunchAgent.Codex, client, true))
            assertFalse(request.send(LaunchAgent.Codex, client, true))
            assertEquals(1, client.writes.size)
            assertContentEquals("codex\r".encodeToByteArray(), client.writes.single())
        }
        for (blocked in listOf(
            resizing.copy(checking = true), resizing.copy(recovering = true),
            resizing.copy(canStopRetrying = true), resizing.copy(resizing = false),
            ConnectionStatus(Phase.Reconnecting),
        )) {
            val client = RecordingConnection()
            val request = CliLaunchRequest(client)
            client.status.value = blocked
            assertFalse(request.send(LaunchAgent.Codex, client, true))
            client.status.value = ready
            assertFalse(request.send(LaunchAgent.Codex, client, true))
            assertTrue(client.writes.isEmpty())
        }
        for (change in 0..3) {
            val client = RecordingConnection()
            val request = CliLaunchRequest(client)
            client.status.value = resizing
            when (change) {
                0 -> client.inputTarget = client.inputTarget.copy(epoch = 2)
                1 -> client.inputTarget = client.inputTarget.copy(identity = "connection:1:pane:2")
                2 -> client.session.value = "\$2"
                3 -> client.pane.value = "%2"
            }
            assertFalse(request.send(LaunchAgent.Codex, client, true))
            client.status.value = ready
            assertFalse(request.send(LaunchAgent.Codex, client, true))
            assertTrue(client.writes.isEmpty())
        }
    }
}
