package kim.jujin.dglc

import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.LocalRepository
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.serialization.json.Json
import java.nio.file.Files
import kotlin.test.*

class AgentNavigationTest {
    private class Connection(id: String, hostId: String = id) : ClientConnection {
        override val host = HostProfile(hostId, id, "example.test", username = "test")
        override val agents = MutableStateFlow(AgentSnapshot())
        override val refreshing = MutableStateFlow(false)
        override val status = MutableStateFlow(ConnectionStatus(Phase.Ready))
        override val remote = MutableStateFlow(RemoteState())
        override val session = MutableStateFlow<String?>("\$1")
        override val pane = MutableStateFlow<String?>("%1")
        override val trustRequest = MutableStateFlow<UnknownHostKey?>(null)
        override val notice = MutableStateFlow<String?>(null)
        override val inputNotice = SnackbarState()
        override val tmuxProblem = MutableStateFlow<TmuxProblem?>(null)
        val targets = mutableListOf<List<String?>>()
        override fun selectTarget(session: String, window: String?, pane: String?) { targets += listOf(session, window, pane) }
        var connects = 0
        var disconnects = 0
        override fun connect() { connects++ }
        override fun input(bytes: ByteArray) { error("navigation must not send input") }
        override fun trust() { error("navigation must not trust") }
        override fun selectSession(id: String) {}
        override fun selectPane(id: String) {}
        override fun createSession(name: String) {}
        override fun manage(command: TmuxCommand) {}
        override fun refresh() {}
        override fun bindSurface(value: TerminalSurface?) {}
        override fun unbindSurface(expected: TerminalSurface) {}
        override fun resize(value: Size) {}
        override fun restore() {}
        override fun disconnect() { disconnects++ }
        override fun close() {}
    }

    @Test fun notificationTitleUsesTheEventHostAndSession() {
        val source = Connection("개발 서버", "dev")
        source.agents.value = AgentSnapshot(server = "server")
        source.remote.value = RemoteState(sessions = listOf(RemoteSession("$1", "다른 세션", 1), RemoteSession("$2", "배포", 0)))
        val otherServer = Connection("other")
        otherServer.agents.value = AgentSnapshot(server = "previous")
        otherServer.remote.value = RemoteState(sessions = listOf(RemoteSession("$2", "이전 세션", 1)))
        val connections = listOf(otherServer, source)
        val event = AgentEvent("e", 1, "server", "r", "parent", "$2", "@1", "%3", "Codex", "Response", "Stop", 1)
        val notice = AgentNotice(source.agentEndpoint, event)
        assertEquals("Codex · 개발 서버 · 배포 · %3", notice.notificationTitle(connections))
        source.remote.value = RemoteState()
        assertEquals("Codex · 개발 서버 · $2 · %3", notice.notificationTitle(connections))
        val child = notice.copy(event = event.copy(actor = "child"))
        assertEquals("Codex · ${source.agentEndpoint} · $2 · %3${t("agent.subagent_suffix")}", child.notificationTitle(listOf(otherServer)))
    }

    @Test fun vibeNoticeNamesItsProjectButNeverTheChat() {
        val event = AgentEvent("ask", 0, "", "", "parent", "", "", "", "Claude", "Approval", "permission", 1)
        val notice = AgentNotice("lab", event, chat = VibeChat("p", "c", "앱", "비공개 첫 메시지"))
        assertEquals("Claude · 개발 서버 · 앱", notice.notificationTitle(emptyList(),
            listOf(HostProfile("lab", "개발 서버", "example.test", username = "test"))))
        assertEquals("Claude · lab · 앱", notice.notificationTitle(emptyList()))
        assertEquals("lab:ask", notice.id)
        assertEquals(vibeChatKey("c"), notice.key)
        assertNull(notice.copy(chat = null).chatPlace(emptyList()))
        val wire = Json { ignoreUnknownKeys = true }.decodeFromString(AgentNotice.serializer(),
            """{"endpoint":"lab","read":false,"event":{"id":"ask","seq":0,"server":"","run":"","actor":"parent","session":"","window":"",
                "pane":"","agent":"Claude","kind":"Approval","event":"permission","at":1},
                "chat":{"project":"p","conversation":"c","projectName":"앱","name":"비공개 첫 메시지"}}""")
        assertEquals(notice, wire)
    }

    @Test fun detailsSelectTheConnectionAndRejectARecreatedPane() {
        val directory = Files.createTempDirectory("dgl-agent-navigation").toFile()
        val credentials = object : CredentialStore {
            override fun read(reference: String): Credential? = null
            override fun write(reference: String, credential: Credential) { error("unexpected credential write") }
            override fun delete(reference: String) { error("unexpected credential delete") }
        }
        val keys = object : KeyTools {
            override fun ed25519(): GeneratedKey = error("unexpected key generation")
            override fun publicKey(credential: Credential): String = error("unexpected key access")
        }
        val model = AppModel(LocalRepository(directory), credentials, "test", keys) { _, _, _, _ -> error("unexpected new connection") }
        try {
            val first = Connection("first", "same-host")
            val second = Connection("second", "same-host")
            model.connections.value = listOf(first, second)
            model.selected.value = second
            model.reconnectSelected(first, "same-host")
            model.disconnectSelected(first, "same-host")
            model.reconnectSelected(second, "wrong-host")
            assertEquals(0, first.connects + first.disconnects + second.connects)
            model.reconnectSelected(second, "same-host")
            assertEquals(1, second.connects)
            second.status.value = second.status.value.copy(canRetryNow = true)
            model.reconnectSelected(second, "same-host")
            assertEquals(1, second.connects)
            model.disconnectSelected(second, "same-host")
            assertEquals(1, second.disconnects)
            assertEquals(0, first.connects + first.disconnects)
            second.status.value = ConnectionStatus(Phase.Ready)
            second.connects = 0
            val observation = AgentObservation("\$2", "@2", "%2", "original-run", "parent", "Claude")
            second.agents.value = AgentSnapshot(server = "server", valid = true, observed_at = System.currentTimeMillis(), observations = listOf(observation))
            model.connections.value = listOf(first, second)
            model.selected.value = first
            model.openAgentObservation(second, observation)
            assertSame(second, model.selected.value)
            assertEquals<List<List<String?>>>(listOf(listOf("\$2", "@2", "%2")), second.targets)
            assertTrue(first.targets.isEmpty())
            second.session.value = observation.session; second.pane.value = observation.pane
            second.status.value = second.status.value.copy(window = observation.window)
            model.openAgentObservation(second, observation)
            assertEquals(1, second.targets.size, "opening the current pane must not request another snapshot")
            assertEquals(0, first.connects + second.connects)
            second.agents.value = second.agents.value.copy(observations = listOf(observation.copy(run = "recreated-run")))
            model.openAgentObservation(second, observation)
            assertEquals(1, second.targets.size)
            assertTrue(model.agentNavigationError.value!!.contains("종료"))
        } finally {
            model.close()
            directory.deleteRecursively()
        }
    }
}
