package kim.jujin.dglc

import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.*
import kotlinx.serialization.json.Json
import kotlin.test.*

class VibeWorkspaceTest {
    @Test fun acknowledgedSavePreservesTheViewportAndDoesNotStealTheActiveTab() {
        val view = VibeMemory()
        view.host = "a"
        val file = VibeDocument(file = "one.rs", text = "base", revision = "one", editable = true)
        val state = VibeHostOverview(project = "p", conversation = "c", detail = VibeDetail(document = file))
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
    @Test fun legacySettingsStayManualAndOptInRoundTrips() {
        val json = Json { encodeDefaults = true }
        val old = json.decodeFromString<Preferences>("{}")
        assertFalse(old.vibeMode)
        assertFalse(json.encodeToString(old).contains("vibeMode"))
        assertTrue(json.decodeFromString<Preferences>(json.encodeToString(old.copy(vibeMode = true))).vibeMode)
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
    @Test fun navigationKeepsTheConversationAndProtectsImeComposition() {
        val view = VibeMemory()
        view.host = "first"
        view.accept("first",VibeHostOverview(project="p",conversation="chat"))
        view.go(VibeScreen.Chat)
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
    @Test fun onlyMatchingAcknowledgementClearsUnchangedDraft() {
        val view=VibeMemory()
        view.host="a"
        val base=VibeHostOverview(project="p",conversation="c",connected=true)
        view.accept("a",base)
        val key=view.key
        val draft=PendingDraft("ack",key,"private")
        view.drafts[key]=TextFieldValue(draft.value)
        view.pendingDrafts["a"]=draft
        view.accept("a",base.copy(busy=true))
        view.accept("a",base.copy(error="uncertain",connected=false))
        assertEquals(draft.value,view.drafts[key]?.text)
        view.pendingDrafts["a"]=draft
        view.drafts[key]=TextFieldValue("next")
        view.accept("a",base.copy(ack="ack"))
        assertEquals("next",view.drafts[key]?.text)
        view.pendingDrafts["a"]=draft.copy(id="next",value="next")
        view.accept("a",base.copy(ack="next",conversation="other"))
        assertNull(view.drafts[key])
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
}
