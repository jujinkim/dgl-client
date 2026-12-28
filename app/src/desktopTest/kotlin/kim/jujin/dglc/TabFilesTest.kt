package kim.jujin.dglc

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.*
import kotlinx.coroutines.flow.MutableStateFlow
import java.nio.file.Files
import kotlin.test.*

class TabFilesTest {
    @Test fun tabsToggleTheirBrowserAndClosingEndsIt() {
        val directory = Files.createTempDirectory("dgl-tab-files").toFile()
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
        val model = AppModel(LocalRepository(directory), credentials, "test", keys) { host, _, _, _ -> Connection(host).also { created += it } }
        val files = Browsers()
        model.fileTabs = files
        try {
            val host = HostProfile("h", "alias", "example.test", username = "test")
            model.modify { it.copy(hosts = listOf(host)) }
            model.open(host.copy(lastSession = "\$1"))
            val first = created.single().also { it.session.value = "\$1" }
            val key = FileTabKey("h", "\$1")
            model.showFiles(first)
            assertEquals(1L, model.fileNavigation.value)
            assertEquals(listOf(key), files.opened)
            assertEquals(setOf(key), model.filesShown.value)
            model.showTerminal(key)
            assertTrue(model.filesShown.value.isEmpty(), "the browser stays open behind the terminal")
            assertTrue(key in files.tabs.value)
            // A tab without a tmux session browses from the server default folder.
            model.open(host)
            val shell = created.last()
            assertNotSame(first, shell)
            model.showFiles(shell)
            assertEquals(FileTabKey("h", null), files.opened.last())
            assertSame(shell, model.selected.value)
            // A session row opens its tab first and shows the browser there.
            model.openFiles(host, "\$2", "%3", "work")
            assertEquals(3L, model.fileNavigation.value)
            val second = created.last()
            assertEquals("\$2", second.host.lastSession)
            assertSame(second, model.selected.value)
            assertTrue(FileTabKey("h", "\$2") in model.filesShown.value)
            model.showFiles(first)
            assertSame(first, model.selected.value)
            val opened = model.fileNavigation.value
            model.showFiles(first)
            assertEquals(opened + 1, model.fileNavigation.value)
            assertEquals(1, files.opened.count { it == key }, "an open browser is reused")
            // Closing the tab ends its browser; closing the browser keeps the tab.
            model.removeConnection(first)
            assertTrue(key in files.closed)
            assertFalse(key in model.filesShown.value)
            model.closeFiles(FileTabKey("h", null))
            assertTrue(shell in model.connections.value)
            assertFalse(FileTabKey("h", null) in model.filesShown.value)
            val pending = FileTabKey("h", "\$2")
            val browser = files.tabs.value.getValue(pending)
            files.tabs.value += pending to browser.copy(transfers = mapOf(1L to FileProgress(queued = true)))
            shell.sessionListing.value = SessionListing(1, emptySet())
            model.reconcileSessionTabs()
            assertTrue(second in model.connections.value, "a missing session waits for its transfer")
            files.tabs.value += pending to browser.copy(editor = TextFileEditor("/work/a", "draft"))
            model.reconcileSessionTabs()
            assertTrue(second in model.connections.value, "a missing session keeps its open document")
            files.tabs.value += pending to browser.copy(transfers = mapOf(1L to FileProgress(done = true)))
            model.reconcileSessionTabs()
            assertFalse(second in model.connections.value)
            assertTrue(pending in files.closed)

            // Home checks list projects without a tab. SFTP needs a real tab whose
            // session is independent of the profile's last attached terminal.
            val remote = host.copy(id = "vibe", lastSession = "$9")
            model.modify { it.copy(hosts = it.hosts + remote) }
            model.foreground = true
            model.expandHost(remote)
            val probe = created.last()
            assertTrue(model.showProjectFiles(probe))
            val tab = assertNotNull(model.selected.value)
            assertNotSame(probe, tab)
            assertNull(tab.host.lastSession)
            assertEquals(FileTabKey("vibe", null), files.opened.last())
            assertTrue(tab in model.connections.value)
            model.collapseHost(remote.id)
            val previous = model.fileNavigation.value
            assertFalse(model.showProjectFiles(probe))
            assertEquals(previous, model.fileNavigation.value)
        } finally { model.close(); directory.deleteRecursively() }
    }
    @Test fun closingAsksOnlyWhileTransfersRunAndTabsShowTheirState() {
        val transfers = mapOf(1L to FileProgress(done = true), 2L to FileProgress(queued = true), 3L to FileProgress(bytes = 4))
        val state = FileTabState("SFTP", transfers = transfers)
        assertEquals(2, state.activeTransfers())
        assertEquals(0, (null as FileTabState?).activeTransfers())
        assertEquals("SFTP", state.tabBadge(shown = true))
        assertEquals(tr("files.tab_transfers", 2), state.tabBadge(shown = false))
        assertNull(state.copy(transfers = mapOf(1L to FileProgress(done = true, error = "Cancelled"))).tabBadge(shown = false))
        assertNull((null as FileTabState?).tabBadge(shown = true), "a tab without a browser has no label")
    }

    @Test fun editorHistorySearchIndentAndFailedSavePreserveTheDraft() {
        val doc = TextFileEditor("/work/a", "  한글")
        doc.change(TextFieldValue("  한글", TextRange(4)))
        doc.change(TextFieldValue("  한글\n", TextRange(5)))
        assertEquals("  한글\n  ", doc.value.text)
        doc.query = "한글"
        doc.replacement = "🌐"
        doc.find()
        assertEquals(TextRange(2, 4), doc.value.selection)
        doc.replace(false)
        assertEquals("  🌐\n  ", doc.value.text)
        doc.history(false)
        assertEquals("  한글\n  ", doc.value.text)
        doc.history(true)
        doc.query = "  "
        doc.replacement = "-"
        doc.replace(true)
        assertEquals("-🌐\n-", doc.beginSave())
        assertNull(doc.beginSave())
        doc.change(TextFieldValue("oops"))
        doc.finishSave("disconnected")
        assertTrue(doc.dirty)
        assertEquals("-🌐\n-", doc.beginSave())
        doc.finishSave(null)
        assertFalse(doc.dirty)
        doc.change(TextFieldValue("한".repeat(TextFileEditor.MAX_BYTES / 3 + 1)))
        assertNotNull(doc.error)
        assertFalse(doc.dirty)
        doc.change(TextFieldValue("한", TextRange(1), TextRange(0, 1)))
        assertEquals("한", doc.beginSave())
        assertNull(doc.value.composition)
    }

    private class Browsers : FileTabs {
        val opened = mutableListOf<FileTabKey>()
        val closed = mutableListOf<FileTabKey>()
        override val tabs = MutableStateFlow<Map<FileTabKey, FileTabState>>(emptyMap())
        override fun open(host: HostProfile, session: String?, pane: String?, name: String?) {
            val key = FileTabKey(host.id, session)
            if (key !in tabs.value) { opened += key; tabs.value += key to FileTabState("SFTP") }
        }
        override fun close(key: FileTabKey) { closed += key; tabs.value -= key }
        override fun browse(key: FileTabKey, path: String?) {}
        override fun trust(key: FileTabKey) {}
        override fun toggle(key: FileTabKey, name: String) {}
        override fun delete(key: FileTabKey, names: Set<String>) {}
        override fun createFolder(key: FileTabKey, name: String) {}
        override fun rename(key: FileTabKey, from: String, name: String) {}
        override fun editText(key: FileTabKey, name: String) {}
        override fun saveText(key: FileTabKey) {}
        override fun closeEditor(key: FileTabKey) {}
        override fun copy(key: FileTabKey, request: FileCopy) {}
        override fun showTransfers(key: FileTabKey, open: Boolean) {}
        override fun clearFinished(key: FileTabKey) {}
        override fun cancel(key: FileTabKey, job: Long) {}
        override fun overwrite(key: FileTabKey, job: Long, expected: String) {}
        override fun retry(key: FileTabKey, job: Long) {}
        override fun shutdown() {}
    }
    private class Connection(override val host: HostProfile) : ClientConnection {
        override val sessionListing = MutableStateFlow<SessionListing?>(null)
        override val refreshing = MutableStateFlow(false)
        override val status = MutableStateFlow(ConnectionStatus())
        override val remote = MutableStateFlow(RemoteState())
        override val session = MutableStateFlow<String?>(null)
        override val pane = MutableStateFlow<String?>(null)
        override val trustRequest = MutableStateFlow<UnknownHostKey?>(null)
        override val notice = MutableStateFlow<String?>(null)
        override val inputNotice = SnackbarState()
        override val tmuxProblem = MutableStateFlow<TmuxProblem?>(null)
        override fun connect() {}
        override fun selectTarget(session: String, window: String?, pane: String?) {}
        override fun trust() {}
        override fun selectSession(id: String) {}
        override fun selectPane(id: String) {}
        override fun createSession(name: String) {}
        override fun manage(command: TmuxCommand) {}
        override fun refresh() {}
        override fun input(bytes: ByteArray) {}
        override fun bindSurface(value: TerminalSurface?) {}
        override fun unbindSurface(expected: TerminalSurface) {}
        override fun resize(value: Size) {}
        override fun restore() {}
        override fun disconnect() {}
        override fun close() {}
    }
}
