package kim.jujin.dglc

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.LocalRepository
import kim.jujin.dglc.storage.MemoryCredentialStore
import kim.jujin.dglc.storage.ProtectedFileStore
import kim.jujin.dglc.ui.*
import kotlinx.serialization.json.*
import java.io.File
import java.nio.file.Files
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.spec.GCMParameterSpec
import kotlin.test.*

class VibeDraftStoreTest {
    /** The product's file format with a key of this process instead of the Android Keystore. */
    private class Sealed(directory: File) : ProtectedFileStore(directory) {
        private val key = KeyGenerator.getInstance("AES").generateKey()
        var locked = false
        override fun protect(plain: ByteArray): ByteArray {
            check(!locked)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key) }
            return cipher.iv + cipher.doFinal(plain)
        }
        override fun unprotect(ciphertext: ByteArray): ByteArray {
            check(!locked)
            return Cipher.getInstance("AES/GCM/NoPadding").run {
                init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, ciphertext.copyOf(12)))
                doFinal(ciphertext.copyOfRange(12, ciphertext.size))
            }
        }
    }

    private fun check(test: (File, Sealed) -> Unit) {
        val directory = Files.createTempDirectory("dgl-vibe-drafts").toFile()
        try { test(directory, Sealed(directory)) } finally { directory.deleteRecursively() }
    }
    private fun store(texts: Sealed, view: VibeMemory, vararg hosts: String = arrayOf("a", "b")) =
        VibeDraftStore(texts, view) { hosts.toSet() }
    private fun File.contents() = walk().filter { it.isFile }.toList()

    @Test fun draftsStayInMemoryUntilTheCopyIsTurnedOnAndTurningItOffRemovesIt() = check { directory, texts ->
        val view = VibeMemory()
        view.drafts["a:p:"] = TextFieldValue("비밀 @src/main.kt", TextRange(3))
        val store = store(texts, view)
        assertTrue(store.available && !store.enabled)
        store.save()
        assertTrue(directory.contents().isEmpty())
        // A credential reference cannot enable restoration or be deleted with drafts.
        val credential = Credential(password = "existing")
        texts.write("vibe-drafts", credential)
        assertFalse(store(texts, view).enabled)
        store.turn(true)
        store.turn(false)
        assertEquals(credential.password, texts.read("vibe-drafts")?.password)
        texts.delete("vibe-drafts")
        store.turn(true)
        val file = directory.contents().single()
        assertEquals("sealed", file.extension)
        for (secret in listOf("비밀", "main.kt", "a:p:")) assertFalse(file.readBytes().decodeToString().contains(secret))
        store.turn(false)
        assertFalse(store.enabled)
        assertTrue(directory.contents().isEmpty())
        store.save()
        assertTrue(directory.contents().isEmpty())
        assertEquals("비밀 @src/main.kt", view.drafts["a:p:"]?.text)
        // Memory-only credentials have no protection to offer, and nothing takes its place.
        val none = VibeDraftStore(MemoryCredentialStore() as? kim.jujin.dglc.storage.ProtectedTexts, view) { setOf("a") }
        assertFalse(none.available)
        none.turn(true)
        assertFalse(none.enabled)
    }

    @Test fun aRestartRestoresTextSelectionAndChoicesOnlyForKnownHosts() = check { directory, texts ->
        val settings = Json.parseToJsonElement("""{"main":{"agent":"Codex","model":"a","effort":"high"}}""")
        val profile = buildJsonObject { put("agent", "Codex"); put("model", "b"); put("effort", "low") }
        val state = VibeHostOverview(connected = true, installed = true, project = "p", projects = listOf(VibeProject("p", settings = settings)))
        val view = VibeMemory()
        view.host = "a"
        view.accept("a", state)
        view.picker = "chat"
        view.chooseProfile(profile)
        view.chooseLevel(2)
        view.planning = true
        val draft = TextFieldValue("긴 요청 @\"src/한글 file.kt\" ", TextRange(5, 2), TextRange(0, 1))
        view.drafts[view.key] = draft
        view.drafts["b:p:"] = TextFieldValue("second")
        view.drafts["gone:p:"] = TextFieldValue("deleted host")
        view.drafts["a:empty:"] = TextFieldValue("")
        store(texts, view).turn(true)

        // A host removed since the last write must not be restored into memory.
        val remaining = VibeMemory()
        assertTrue(store(texts, remaining, "a").restore())
        assertEquals(setOf("a:p:"), remaining.drafts.keys.toSet())

        val next = VibeMemory()
        next.drafts["b:p:"] = TextFieldValue("newer")
        val restored = store(texts, next)
        assertTrue(restored.enabled && restored.restore())
        next.host = "a"
        next.accept("a", state)
        assertEquals(draft.copy(composition = null), next.drafts[next.key])
        assertEquals("Codex · b · low", next.composerProfile)
        assertEquals(2, next.level)
        assertTrue(next.planning)
        assertEquals("newer", next.drafts["b:p:"]?.text)
        assertEquals(setOf("a:p:", "b:p:"), next.drafts.keys.toSet())

        // Only the receipt of an unchanged draft clears it, here and in the copy.
        next.pendingDrafts["a"] = PendingDraft("sent", next.key, draft.text, next.initialOptions, plan = true)
        next.accept("a", state.copy(error = "refused"))
        restored.save()
        assertTrue("a:p:" in VibeMemory().also { store(texts, it).restore() }.drafts)
        next.pendingDrafts["a"] = PendingDraft("sent", "a:p:", draft.text, next.initialOptions, plan = true)
        next.accept("a", state.copy(conversation = "made", ack = "sent"))
        restored.save()
        assertEquals(setOf("b:p:"), VibeMemory().also { store(texts, it).restore() }.savedDrafts().keys)
    }

    @Test fun optionsWithoutTextSurviveAnEncryptedRestartButDoNotMarkOrOpenADraft() = check { directory, texts ->
        val state = VibeHostOverview(project = "p", projects = listOf(VibeProject("p")))
        val view = VibeMemory()
        view.host = "a"
        view.accept("a", state)
        val store = store(texts, view)
        store.turn(true)
        view.picker = "chat"
        val profile = buildJsonObject { put("agent", "Codex"); put("model", "chosen"); put("effort", "high") }
        view.chooseProfile(profile)
        view.chooseLevel(2)
        view.planning = true
        view.accept("a", state.copy(project = "other"))
        view.planning = true
        store.save()
        assertFalse(directory.contents().single().readBytes().decodeToString().contains("chosen"))

        val next = VibeMemory()
        val copy = store(texts, next)
        assertTrue(copy.restore())
        assertTrue(next.drafts.isEmpty())
        assertEquals(setOf("a:p:", "a:other:"), next.savedDrafts().keys)
        next.host = "a"
        next.accept("a", state.copy(project = "other"))
        assertTrue(next.planning)
        assertNull(next.initialOptions)
        next.accept("a", state)
        assertEquals(profile, next.composerChoice)
        assertEquals(2, next.level)
        assertTrue(next.planning)
        assertFalse(next.hasDraft(next.key))
        next.openProjectByName("a", "p")
        assertEquals(JsonPrimitive(true), next.pending?.get("latest"))
        copy.turn(false)
        assertTrue(directory.contents().isEmpty())
        assertEquals(profile, next.initialOptions?.get("profile"))
        assertFalse(store(texts, VibeMemory()).enabled)
    }

    @Test fun aDelayedRestoreRespectsPlanChangesAndAcknowledgedFirstMessages() = check { _, texts ->
        fun page() = VibeMemory().apply {
            host = "a"
            accept("a", VibeHostOverview(project = "p", projects = listOf(VibeProject("p"))))
        }
        val before = page()
        before.planning = true
        before.drafts["a:p:"] = TextFieldValue("old request")
        before.drafts["a:q:"] = TextFieldValue("before sending")
        before.drafts["b:p:"] = TextFieldValue("keep me")
        store(texts, before).turn(true)

        val after = page()
        texts.locked = true
        val copy = store(texts, after)
        assertFalse(copy.restore())
        after.planning = true
        after.planning = false
        val first = after.overview
        after.drafts["a:q:"] = TextFieldValue("sent")
        after.pendingDrafts["a"] = PendingDraft("receipt", "a:q:", "sent")
        after.accept("a", first.copy(connected = true, installed = true, project = "q",
            conversation = "new", ack = "receipt"))
        assertFalse(after.hasDraft("a:q:"))
        after.accept("a", first)
        copy.save()
        texts.locked = false
        copy.save()
        assertFalse(after.planning)
        assertFalse(after.hasDraft(after.key))
        assertFalse(after.hasDraft("a:q:"))
        assertEquals("keep me", after.drafts["b:p:"]?.text)
        val reopened = page()
        assertTrue(store(texts, reopened).restore())
        assertEquals(setOf("b:p:"), reopened.savedDrafts().keys)
    }

    @Test fun aBrokenCopyIsReportedWithoutPlainTextAndAnUnreadOneIsNotOverwrittenByNothing() = check { directory, texts ->
        val view = VibeMemory()
        view.drafts["a:p:"] = TextFieldValue("private")
        texts.locked = true
        val refused = store(texts, view)
        refused.turn(true)
        assertFalse(refused.enabled)
        assertTrue(directory.contents().isEmpty())
        assertFalse("private" in refused.problem || "private" in view.warning)
        assertTrue(refused.problem.isNotEmpty())
        texts.locked = false
        refused.turn(true)
        val bytes = directory.contents().single().readBytes()

        val later = VibeMemory()
        texts.locked = true
        val store = store(texts, later)
        assertFalse(store.restore())
        assertTrue(later.drafts.isEmpty() && later.warning.isNotEmpty())
        store.save()
        assertContentEquals(bytes, directory.contents().single().readBytes())
        // The key store answers again: nothing was lost and new text joins it.
        later.drafts["b:p:"] = TextFieldValue("new")
        store.save()
        assertContentEquals(bytes, directory.contents().single().readBytes())
        texts.locked = false
        store.save()
        assertEquals(setOf("a:p:", "b:p:"), VibeMemory().also { store(texts, it).restore() }.drafts.keys.toSet())
        later.drafts["a:p:"] = TextFieldValue("x".repeat(5 * 1024 * 1024))
        store.save()
        assertTrue(store.problem.isNotEmpty())
        assertEquals(1, directory.contents().size)
        // Whatever remains of an interrupted write goes with the copy.
        File(directory, directory.contents().single().name + ".tmp").writeBytes(bytes)
        store.turn(false)
        assertTrue(directory.contents().isEmpty())
    }

    @Test fun theChoiceStaysOutOfSettingsAndSurvivesTheAppBeingClosed() = check { directory, texts ->
        val keys = object : KeyTools {
            override fun ed25519(): GeneratedKey = error("unused")
            override fun publicKey(credential: Credential): String = error("unused")
        }
        fun model() = AppModel(LocalRepository(File(directory, "settings")), texts, "test", keys) { _, _, _, _ -> error("unused") }
        val first = model()
        first.modify { it.copy(hosts = listOf(HostProfile("a", "Lab", "example.test", username = "test"))) }
        first.vibeDrafts.turn(true)
        first.vibe.drafts["a:p:"] = TextFieldValue("last words", TextRange(4))
        // Removing the task is the last chance to save.
        first.close()
        val settings = File(directory, "settings/settings.json").readText()
        assertFalse("last words" in settings || "raft" in settings)
        val second = model()
        try {
            assertTrue(second.vibeDrafts.enabled)
            assertEquals(TextFieldValue("last words", TextRange(4)), second.vibe.drafts["a:p:"])
        } finally { second.close() }
    }

    @Test fun onlyNewChatSlotsCrossRestartsAndExistingChatInputStaysInMemory() = check { _, texts ->
        val view = VibeMemory()
        view.host = "a"
        view.accept("a", VibeHostOverview(project = "p", conversation = "chat"))
        view.planning = true
        val existing = TextFieldValue("private existing", TextRange(1, 3))
        view.editDraft(view.key, existing)
        view.drafts["a:p:"] = TextFieldValue("first")
        view.drafts["a:other:"] = TextFieldValue("second")
        view.drafts["b:p:"] = TextFieldValue("third")
        val store = store(texts, view)
        store.turn(true)
        val file = assertNotNull(texts.readText("vibe-drafts"))
        assertEquals(setOf("a:p:", "a:other:", "b:p:"), Json.parseToJsonElement(file).jsonObject.keys)
        assertFalse("private existing" in file)
        val next = VibeMemory()
        assertTrue(store(texts, next).restore())
        assertEquals(listOf("first", "second", "third"), listOf("a:p:", "a:other:", "b:p:").map { next.drafts[it]?.text })
        next.restoreDrafts(mapOf("a:p:chat" to SavedDraft("old", plan = true)))
        assertNull(next.drafts[view.key])
        store.turn(false)
        assertEquals(existing, view.drafts[view.key])
        assertTrue(view.planning)
        assertTrue(VibeMemory().also { store(texts, it).restore() }.drafts.isEmpty())
    }
}
