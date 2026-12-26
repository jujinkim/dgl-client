package kim.jujin.dglc

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.*
import kotlinx.serialization.json.*
import kotlin.test.*

class VibeWorkspaceTest {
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
            view.send()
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
            assertEquals(VibeScreen.Chat, view.screen)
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
        view.task = "previous-task"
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
        view.drafts[key]=TextFieldValue(assertNotNull(draft.value))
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
    @Test fun firstMessageChoicesAreScopedAndSurviveFailedOrEditedDrafts() {
        val view = VibeMemory()
        val settings = Json.parseToJsonElement("""{"main":{"agent":"Codex","model":"a","effort":"high"},"orchestrate":true}""")
        val profile = Json.parseToJsonElement("""{"agent":"Codex","model":"b","effort":"low"}""").jsonObject
        val base = VibeHostOverview(connected=true, project="one",
            projects=listOf("one","two").map { VibeProject(id=it, settings=settings) },
            conversations=listOf(VibeConversation(id="existing",orchestrate=1)))
        view.host = "a"
        view.accept("a",base)
        view.picker = "chat"
        view.chooseProfile(profile)
        assertTrue(view.orchestrating)
        view.toggleOrchestration()
        val options = assertNotNull(view.initialOptions)
        assertEquals(profile,options["profile"])
        assertEquals(JsonPrimitive(false),options["orchestrate"])
        assertEquals(settings,view.project?.settings)
        val key = view.key
        view.drafts[key] = TextFieldValue("first")
        view.accept("a",base.copy(project="two"))
        assertNull(view.initialOptions)
        assertNull(view.drafts[view.key])
        assertTrue(view.orchestrating)
        view.host = "b"
        view.accept("b",base)
        assertNull(view.initialOptions)
        view.host = "a"
        view.accept("a",base.copy(conversation="existing"))
        assertTrue(view.orchestrating)
        assertEquals("Codex · a · high",view.composerProfile)
        view.accept("a",base)
        assertFalse(view.orchestrating)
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
        assertTrue(view.orchestrating)
        assertEquals("Codex · a · high",view.composerProfile)
    }
    @Test fun firstMessageReceiptProtectsNewChoicesCompositionAndOtherPrompts() {
        val view = VibeMemory()
        view.host = "host"
        val state = VibeHostOverview(connected=true, project="p", projects=listOf(VibeProject(id="p")))
        view.accept(view.host,state)
        view.toggleOrchestration()
        val key = view.key
        val initial = assertNotNull(view.initialOptions)
        assertEquals(setOf("orchestrate"), initial.keys)
        val composing = TextFieldValue("한", composition=androidx.compose.ui.text.TextRange(0,1))
        view.drafts[key] = composing
        view.pendingDrafts[view.host] = PendingDraft("first",key,"한",initial)
        view.accept(view.host,state.copy(ack="first"))
        assertEquals(composing,view.drafts[key])
        assertEquals(initial,view.initialOptions)
        view.drafts[key] = TextFieldValue("draft")
        view.pendingDrafts[view.host] = PendingDraft("module",key,null,initial)
        view.accept(view.host,state.copy(ack="module"))
        assertEquals("draft",view.drafts[key]?.text)
        assertEquals(initial,view.initialOptions)
        view.pendingDrafts[view.host] = PendingDraft("next",key,"draft",initial)
        view.toggleOrchestration()
        view.accept(view.host,state.copy(ack="next"))
        assertNull(view.drafts[key])
        assertEquals(JsonPrimitive(false),view.initialOptions?.get("orchestrate"))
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
