package kim.jujin.dglc

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlin.test.*

@OptIn(ExperimentalCoroutinesApi::class)
class TextComposerTest {
    private class Connection : ClientConnection {
        override val host = HostProfile("composer", "composer", "example.test", username = "test")
        override val refreshing = MutableStateFlow(false)
        override val status = MutableStateFlow(ConnectionStatus(Phase.Ready))
        override val remote = MutableStateFlow(RemoteState())
        override val session = MutableStateFlow<String?>("\$1")
        override val pane = MutableStateFlow<String?>("%1")
        override val trustRequest = MutableStateFlow<UnknownHostKey?>(null)
        override val notice = MutableStateFlow<String?>(null)
        override val inputNotice = SnackbarState()
        override val tmuxProblem = MutableStateFlow<TmuxProblem?>(null)
        var epoch = 1L
        val writes = mutableListOf<ByteArray>()
        private val results = mutableListOf<CompletableDeferred<InputCompletion>>()
        val result get() = results.last()
        var enterSupported = true
        var enterFailure: Exception? = null
        override fun encodeKeyboard(key: String, text: String?, modifiers: TerminalModifiers, applicationCursor: Boolean): ByteArray? {
            assertEquals("enter", key)
            assertNull(text)
            assertEquals(TerminalModifiers(), modifiers)
            assertFalse(applicationCursor)
            return if (enterSupported) TerminalKey.Enter.bytes() else null
        }
        override fun captureInputTarget() = InputTarget(epoch, session.value, pane.value!!)
        override suspend fun sendInput(target: InputTarget, bytes: ByteArray): InputCompletion {
            assertEquals(captureInputTarget(), target)
            if (writes.isNotEmpty()) enterFailure?.let { throw it }
            val result = CompletableDeferred<InputCompletion>()
            writes += bytes
            results += result
            return result.await()
        }
        override fun input(bytes: ByteArray) = error("Composer must use acknowledged input")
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
    private val paste: suspend (String) -> ByteArray = { text -> text.encodeToByteArray() }

    @Test fun savedTextsAreSharedExactBoundedAndInsertedAtTheSelection() = runTest {
        val history = ComposerHistory()
        val client = Connection()
        val draft = TextComposer(client, this, history)
        val other = TextComposer(Connection(), this, history)
        draft.open()
        for (text in listOf("", " \t\n\r", "\u3000")) {
            draft.edit(TextFieldValue(text))
            draft.saveAndClear()
            assertEquals(text, draft.value.value.text)
            assertTrue(history.entries.value.isEmpty())
        }
        val original = "  한글😀\n둘째 줄\n"
        draft.edit(TextFieldValue(original, TextRange(2, 4)))
        draft.saveAndClear()
        assertTrue(draft.opened.value)
        assertEquals(TextFieldValue(), draft.value.value)
        val entry = history.entries.value.single()
        assertEquals(original, entry.text)
        other.open()
        other.edit(TextFieldValue("앞😀뒤", TextRange(3, 1)))
        other.insert(entry)
        assertEquals(TextFieldValue("앞" + original + "뒤", TextRange(1 + original.length)), other.value.value)
        other.insert(entry)
        assertEquals("앞" + original + original + "뒤", other.value.value.text)
        assertSame(entry, history.entries.value.single())
        assertTrue(client.writes.isEmpty())

        history.save(original.trim())
        val later = entry.savedAt.plusSeconds(1)
        history.save(original, later)
        assertEquals(later, history.entries.value.first().savedAt)
        assertEquals(listOf(original, original.trim()), history.entries.value.map { it.text })
        history.remove(history.entries.value.last())
        assertEquals(original, history.entries.value.single().text)
        repeat(11) { history.save("$it") }
        assertEquals((10 downTo 1).map { "$it" }, history.entries.value.map { it.text })
        history.setLimit(100)
        repeat(60) { history.save("$it") }
        assertEquals(50, history.entries.value.size)
        history.setLimit(0)
        assertEquals("59", history.entries.value.single().text)
        history.clear()
        assertTrue(history.entries.value.isEmpty())
        draft.close(); other.close()
    }

    @Test fun unicodeSelectionDraftAndCompletionAreConnectionOwned() = runTest {
        val client = Connection()
        val draft = TextComposer(client, this)
        val other = TextComposer(Connection(), this, draft.history)
        other.edit(TextFieldValue("다른 탭"))
        val edited = TextFieldValue("한글😀\n두 번째 줄", TextRange(2, 4))
        draft.open(); draft.edit(edited); draft.dismiss(); draft.open()
        assertEquals(edited, draft.value.value)
        assertEquals("다른 탭", other.value.value.text)
        draft.send({ true }, paste); draft.send({ true }, paste, enter = true); runCurrent()
        assertEquals(1, client.writes.size)
        assertContentEquals(edited.text.encodeToByteArray(), client.writes.single())
        assertTrue(draft.sending.value)
        draft.saveAndClear()
        assertTrue(draft.history.entries.value.isEmpty())
        draft.edit(TextFieldValue("cannot overwrite in flight"))
        draft.dismiss()
        assertEquals(edited, draft.value.value)
        client.result.complete(InputCompletion()); runCurrent()
        assertEquals("", draft.value.value.text)
        assertFalse(draft.opened.value)
        assertFalse(draft.sending.value)
        assertEquals(edited.text, other.history.entries.value.single().text)
        assertEquals("다른 탭", other.value.value.text)
        draft.close(); other.close()
    }

    @Test fun failedSendPreservesDraftAndNeverAutomaticallyRetries() = runTest {
        val client = Connection(); val draft = TextComposer(client, this)
        draft.open(); draft.edit(TextFieldValue("한글\n😀"))
        draft.send({ true }, paste, enter = true); runCurrent()
        assertEquals("한글\n😀", client.writes.single().decodeToString())
        client.result.complete(InputCompletion("Network")); runCurrent(); advanceUntilIdle()
        assertEquals("한글\n😀", draft.value.value.text)
        assertEquals("Network", draft.error.value)
        assertTrue(draft.history.entries.value.isEmpty())
        assertEquals(1, client.writes.size)
        assertFalse(draft.sending.value)
        draft.close()
        assertTrue(draft.value.value.text.isEmpty())
    }

    @Test fun changedTargetsBeforeAndDuringPreparationDoNotSend() = runTest {
        for (change in 0..3) {
            val client = Connection(); val draft = TextComposer(client, this)
            var selected = true
            draft.open(); draft.edit(TextFieldValue("draft"))
            val ready = CompletableDeferred<Unit>()
            draft.send({ selected }, { text -> ready.await(); paste(text) })
            runCurrent()
            when (change) {
                0 -> client.epoch++
                1 -> client.session.value = "\$2"
                2 -> client.pane.value = "%2"
                3 -> selected = false
            }
            ready.complete(Unit); runCurrent()
            draft.send({ selected }, paste); runCurrent()
            assertTrue(client.writes.isEmpty())
            assertEquals("draft", draft.value.value.text)
            assertTrue(draft.history.entries.value.isEmpty())
            assertNotNull(draft.error.value)
            draft.close()
        }
    }

    @Test fun emptyAndOversizedPastesNeverEnterQueue() = runTest {
        val client = Connection(); val draft = TextComposer(client, this)
        draft.open(); draft.send({ true }, paste); runCurrent()
        draft.edit(TextFieldValue("한".repeat(21846))); draft.send({ true }, paste); runCurrent()
        draft.edit(TextFieldValue("a".repeat(65536)))
        draft.send({ true }, { text -> "\u001b[200~${text}\u001b[201~".encodeToByteArray() }, enter = true); runCurrent()
        assertTrue(client.writes.isEmpty())
        assertNotNull(draft.error.value)
        draft.send({ true }, paste, enter = true); runCurrent()
        assertEquals(65536, client.writes.single().size)
        client.result.complete(InputCompletion()); runCurrent()
        assertEquals(2, client.writes.size)
        assertContentEquals(TerminalKey.Enter.bytes(), client.writes.last())
        client.result.complete(InputCompletion()); runCurrent(); draft.close()
    }

    @Test fun clipboardPasteChecksLimitsAndTargetsAndSendsOnceWithoutRetry() = runTest {
        val client = Connection()
        val target = client.captureInputTarget()
        for ((destination, current, text) in listOf(Triple(target, true, ""), Triple(target, true, "a".repeat(65537)),
            Triple(null, true, "x"), Triple(target, false, "x")))
            assertNotNull(pasteTerminalText(client, destination, { current }, text, paste))
        client.epoch++
        assertNotNull(pasteTerminalText(client, target, { true }, "stale", paste), "a reconnect replaces the captured target")
        val fresh = client.captureInputTarget()
        val ready = CompletableDeferred<Unit>()
        val changed = async { pasteTerminalText(client, fresh, { true }, "x") { text -> ready.await(); paste(text) } }
        runCurrent(); client.pane.value = "%2"; ready.complete(Unit)
        assertNotNull(changed.await(), "the pane changed while the paste was prepared")
        val current = client.captureInputTarget()
        assertNotNull(pasteTerminalText(client, current, { true }, "a".repeat(65536)) { text -> "\u001b[200~$text\u001b[201~".encodeToByteArray() })
        assertEquals("Paste exceeds", pasteTerminalText(client, current, { true }, "x") { error("Paste exceeds") })
        assertTrue(client.writes.isEmpty())
        val sent = async { pasteTerminalText(client, current, { true }, "한글\n😀", paste) }
        runCurrent()
        assertEquals("한글\n😀", client.writes.single().decodeToString())
        client.result.complete(InputCompletion("Network"))
        assertEquals("Network", sent.await())
        runCurrent(); assertEquals(1, client.writes.size, "a failed paste is never resent")
        val accepted = async { pasteTerminalText(client, current, { true }, "ok", paste) }
        runCurrent(); client.result.complete(InputCompletion())
        assertNull(accepted.await())
    }

    @Test fun enterWaitsForTextCompletionAndIsAcknowledgedSeparately() = runTest {
        val client = Connection(); val draft = TextComposer(client, this)
        val edited = TextFieldValue("한글😀\n끝\n", TextRange(2, 4))
        draft.open(); draft.edit(edited)
        draft.send({ true }, { it.replace('\n', '\r').encodeToByteArray() }, enter = true)
        draft.send({ true }, paste); runCurrent()
        assertEquals(1, client.writes.size)
        assertContentEquals(edited.text.replace('\n', '\r').encodeToByteArray(), client.writes.single())
        assertTrue(draft.sending.value)
        client.result.complete(InputCompletion()); runCurrent()
        assertEquals(2, client.writes.size)
        assertContentEquals(TerminalKey.Enter.bytes(), client.writes.last())
        assertEquals(edited, draft.value.value)
        assertTrue(draft.opened.value)
        assertTrue(draft.sending.value)
        val saved = draft.history.entries.value.single()
        assertEquals(edited.text, saved.text)
        draft.insert(saved)
        draft.edit(TextFieldValue("blocked")); draft.send({ true }, paste); runCurrent()
        assertEquals(edited, draft.value.value)
        assertEquals(2, client.writes.size)
        client.result.complete(InputCompletion()); runCurrent()
        assertEquals("", draft.value.value.text)
        assertFalse(draft.opened.value)
        assertFalse(draft.sending.value)
        assertNull(draft.error.value)
        assertSame(saved, draft.history.entries.value.single(), "Enter must not save a second time")
        // Choosing the other button on the next draft must never inherit Enter.
        draft.open(); draft.edit(TextFieldValue("plain"))
        draft.send({ true }, paste); runCurrent()
        client.result.complete(InputCompletion()); runCurrent()
        assertEquals(3, client.writes.size)
        assertFalse(draft.opened.value)
        draft.close()
    }

    @Test fun enterFailurePreservesDeliveredTextWithoutRetry() = runTest {
        for (failure in 0..2) {
            val client = Connection(); val draft = TextComposer(client, this)
            draft.open(); draft.edit(TextFieldValue("delivered"))
            draft.send({ true }, paste, enter = true); runCurrent()
            when (failure) {
                1 -> client.enterSupported = false
                2 -> client.enterFailure = IllegalStateException("queue full")
            }
            client.result.complete(InputCompletion()); runCurrent()
            if (failure == 0) { client.result.complete(InputCompletion("Network")); runCurrent() }
            advanceUntilIdle()
            assertEquals(if (failure == 0) 2 else 1, client.writes.size)
            assertEquals("delivered", draft.value.value.text)
            assertEquals("delivered", draft.history.entries.value.single().text)
            assertTrue(draft.opened.value)
            assertFalse(draft.sending.value)
            assertContains(draft.error.value!!, "Enter")
            draft.close()
        }
    }

    @Test fun changedTargetsAfterTextDoNotSendEnter() = runTest {
        for (change in 0..3) {
            val client = Connection(); val draft = TextComposer(client, this)
            var selected = true
            draft.open(); draft.edit(TextFieldValue("delivered"))
            draft.send({ selected }, paste, enter = true); runCurrent()
            when (change) {
                0 -> client.epoch++
                1 -> client.session.value = "\$2"
                2 -> client.pane.value = "%2"
                3 -> selected = false
            }
            client.result.complete(InputCompletion()); runCurrent(); advanceUntilIdle()
            assertEquals(1, client.writes.size)
            assertEquals("delivered", draft.value.value.text)
            assertEquals("delivered", draft.history.entries.value.single().text)
            assertContains(draft.error.value!!, "Enter")
            assertFalse(draft.sending.value)
            draft.close()
        }
    }

    @Test fun sizeGenerationIsNotAnInputDestinationChange() {
        fun target(connection: Int = 1, pane: Int = 2, size: Int = 3) =
            """{"connection":7,"pane_id":"%1","generation":{"connection":$connection,"pane":$pane,"size":$size}}"""
        assertEquals(inputTargetIdentity(target()), inputTargetIdentity(target(size = 99)))
        assertNotEquals(inputTargetIdentity(target()), inputTargetIdentity(target(connection = 2)))
        assertNotEquals(inputTargetIdentity(target()), inputTargetIdentity(target(pane = 3)))
    }
}
