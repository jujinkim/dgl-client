package kim.jujin.dglc

import androidx.compose.runtime.Composable
import androidx.compose.ui.semantics.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.LocalRepository
import kim.jujin.dglc.storage.MemoryCredentialStore
import kim.jujin.dglc.ui.*
import kotlinx.serialization.json.*
import kotlin.test.*

class VibeImportTest {
    private fun client(id: String = "lab") = WorkspaceTest.Connection(HostProfile(id, id, "example.test", username = "test"))
    private val longModel = "sonnet-with-a-very-long-model-name-" + "x".repeat(40)

    // The shape of the core: null for a missing side, a number for the level.
    private val state = vibeJson.decodeFromString<VibeHostOverview>("""{
        "version":7,"connected":true,"installed":true,"project":"p","conversation":"c",
        "conversations":[{"id":"c","name":"Chat","orchestrate":1,"profile":{"agent":"Claude","model":"sonnet","effort":""}}],
        "projects":[{"id":"p","name":"Target","path":"/t","revision":3,"settings":{"isolate":true,"autoPlan":true,
            "main":{"agent":"Claude","model":"sonnet","effort":""},"roles":{"docs":{"agent":"Claude","model":"sonnet","effort":""}},"fallback":[]}},
            {"id":"a","name":"Same name","path":"/work/a"},{"id":"b","name":"Same name","path":"/work/b"}],
        "imports":[
            {"project":"a","name":"Same name","path":"/work/a","token":"t1","ready":true,"notice":"","items":[
                {"kind":"main","name":"","state":"changed","current":{"agent":"Claude","model":"sonnet","effort":""},
                    "next":{"agent":"Codex","model":"gpt","effort":"high"},"error":""},
                {"kind":"role","name":"docs","state":"removed","current":{"agent":"Claude","model":"sonnet","effort":""},"next":null,"error":""},
                {"kind":"role","name":"review","state":"added","current":null,"next":{"agent":"Claude","model":"$longModel","effort":"low"},"error":""},
                {"kind":"fallback","name":"1","state":"added","current":null,"next":{"agent":"Codex","model":"gpt","effort":"high"},"error":""},
                {"kind":"level","name":"","state":"kept","current":2,"next":2,"error":""}]},
            {"project":"b","name":"Same name","path":"/work/b","token":"t2","ready":false,"notice":"nothing to change","items":[
                {"kind":"level","name":"","state":"kept","current":0,"next":0,"error":""}]}]
    }""")

    private fun view(client: ClientConnection = client(), live: () -> Boolean = { true }): VibeMemory {
        val view = VibeMemory { live() }
        view.host = "lab"
        view.bind(client)
        view.accept("lab", state)
        view.go(VibeScreen.Chat)
        view.showCategory(VibeCategory.ModelsRoles)
        return view
    }
    private fun VibeMemory.compare(id: String = "a"): ImportReview {
        setupImport = SetupImport()
        reviewImport(id)
        return assertNotNull(setupImport?.review)
    }
    private fun VibeMemory.update(change: VibeHostOverview.() -> VibeHostOverview) =
        accept(host, overview.change().let { it.copy(version = it.version + 1) })
    private fun VibeHostOverview.source(change: VibeImport.() -> VibeImport) =
        copy(imports = imports.map { if (it.project == "a") it.change() else it })

    private fun List<SemanticsNode>.texts() = flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
    private fun SemanticsNode.press() = assertTrue(config[SemanticsActions.OnClick].action!!.invoke())
    private fun List<SemanticsNode>.named(label: String) = single {
        it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(label) == true
    }
    private fun show(view: VibeMemory, width: Int = 360, height: Int = 640, scale: Float = 1f, check: (List<SemanticsNode>) -> Unit) =
        inspectVibePanel(width, height, scale, { view.AgentSettings({}, narrow = width < 680) }, check)

    @Test fun onlyOfferedProjectsAreListedAndComparingOrCancellingSendsNothing() {
        val client = client()
        val view = view(client)
        view.bind(client("other"))
        view.accept("other", state.copy(imports = listOf(VibeImport("z", "Elsewhere", "/z", "tz", true))))
        val before = view.overview
        show(view) { it.vibeControl(t("vibe.import_project")).press() }
        show(view) { nodes ->
            val texts = nodes.texts()
            assertTrue("/work/a" in texts && "/work/b" in texts)
            for (missing in listOf("Target", "/t", "Elsewhere", t("vibe.import_apply"))) assertFalse(missing in texts, missing)
            nodes.vibeControl("/work/a").press()
        }
        show(view, height = 2000) { nodes ->
            // Every row is one element that names the setting, its state and both values.
            val rows = nodes.filter { node -> node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == t("vibe.import_next") } == true }
                .map { node -> node.config[SemanticsProperties.Text].map { it.text } }.filter { it.size > 2 }
            val now = t("vibe.import_current")
            val then = t("vibe.import_next")
            val plain = "Claude · sonnet · ${t("vibe.default")}"
            assertEquals(listOf(
                listOf(t("vibe.main"), t("vibe.import_changed"), now, plain, then, "Codex · gpt · high"),
                listOf("${t("vibe.role")}  ·  docs", t("vibe.import_removed"), now, plain, then, t("vibe.import_unset")),
                listOf("${t("vibe.role")}  ·  review", t("vibe.import_added"), now, t("vibe.import_unset"), then, "Claude · $longModel · low"),
                listOf("${t("vibe.fallback")}  1", t("vibe.import_added"), now, t("vibe.import_unset"), then, "Codex · gpt · high"),
                listOf(t("vibe.collaboration"), t("vibe.import_kept"), now, "2  ${t("vibe.level_2")}", then, "2  ${t("vibe.level_2")}"),
            ), rows)
            nodes.vibeControl(t("vibe.cancel")).press()
        }
        assertNull(view.setupImport)
        assertEquals(VibeScreen.Settings to VibeCategory.ModelsRoles, view.popup to view.category)
        // The same setup and an empty list offer nothing to apply.
        view.compare("b")
        show(view) { nodes ->
            assertTrue("nothing to change" in nodes.texts())
            assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
        }
        view.applyImport(view.setupImport!!.review!!)
        view.dismissPopup()
        assertSame(before, view.overview)
        view.update { copy(imports = emptyList()) }
        show(view) { assertTrue(t("vibe.import_empty") in it.texts()) }
        assertTrue(client.requests.isEmpty())
    }

    @Test fun applyingSendsThePinnedComparisonOnceAndEndsWithItsReceipt() {
        val client = client()
        val view = view(client)
        val review = view.compare()
        // Unrelated changes raise the version but keep the comparison.
        view.update { copy(projects = projects.map { it.copy(revision = it.revision + 1) }) }
        show(view) { nodes ->
            val apply = nodes.vibeControl(t("vibe.import_apply"))
            apply.press()
            apply.press()
        }
        assertEquals(command("importSettings", "source" to "a", "token" to "t1", "confirmed" to true).toString(), client.requests.single())
        assertTrue(view.overview.busy && review.receipt == "request-1")
        show(view) { nodes ->
            assertTrue(t("agent.saving") in nodes.texts())
            for (label in listOf("vibe.cancel", "vibe.import_apply")) assertFalse(t(label) in nodes.texts())
        }
        view.update { copy(progress = null) }
        assertNotNull(view.setupImport)
        view.update { copy(busy = false, ack = "request-1", error = "", imports = emptyList()) }
        assertNull(view.setupImport)
        assertEquals(VibeScreen.Settings to VibeCategory.ModelsRoles, view.popup to view.category)
        assertEquals("Claude · sonnet", view.composerProfile)
        assertEquals(1, client.requests.size)
    }

    @Test fun aCheckUpdatesTheReasonButAChangedOrMissingSourceNeedsANewComparison() {
        val client = client()
        val view = view(client)
        val review = view.compare()
        val shown = review.source
        review.scroll.dispatchRawDelta(200f)
        view.update { source { copy(name = "renamed", ready = false, notice = "blocked",
            items = items.mapIndexed { i, item -> if (i == 0) item.copy(error = "sign in first") else item }) } }
        assertEquals(0, review.scroll.value)
        assertEquals(shown.name to shown.token, review.source.name to review.source.token)
        show(view) { nodes ->
            assertTrue("blocked" in nodes.texts() && "sign in first" in nodes.texts())
            assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
        }
        view.update { copy(imports = state.imports, busy = true) }
        assertEquals(shown, review.source)
        show(view) { nodes ->
            assertTrue(t("vibe.busy") in nodes.texts())
            assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
        }
        view.update { copy(busy = false) }
        assertEquals("", review.problem)
        for (change in listOf<VibeHostOverview.() -> VibeHostOverview>({ source { copy(token = "newer") } }, { copy(imports = emptyList()) })) {
            view.update { copy(imports = state.imports) }
            val old = view.compare()
            view.update(change)
            // The old state coming back does not revive what the user has to compare again.
            view.update { copy(imports = state.imports) }
            assertEquals(t("vibe.stale"), old.problem)
            show(view) { nodes ->
                assertTrue(t("vibe.stale") in nodes.texts())
                assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
            }
            view.applyImport(old)
            view.dismissPopup()
            view.reviewImport("a")
            // A late tap on the replaced comparison does nothing either.
            view.applyImport(old)
        }
        assertTrue(client.requests.isEmpty())
        view.applyImport(view.setupImport!!.review!!)
        assertEquals(1, client.requests.size)
    }

    @Test fun anotherConnectionProjectOrHostNeverReceivesTheComparison() {
        var live = true
        val client = client()
        val changes = listOf<VibeMemory.() -> Unit>(
            { client.generation++; bind(client); accept("lab", state) },
            { val next = client(); bind(next); accept("lab", state) },
            { unbind("lab") },
            { live = false; update { this } },
            { update { copy(connected = false) } },
            { update { copy(project = "a") } },
        )
        for ((i, change) in changes.withIndex()) {
            live = true
            val view = view(client) { live }
            val review = view.compare()
            view.change()
            live = true
            view.applyImport(review)
            assertEquals(t("vibe.stale"), review.problem, "$i")
        }
        for (leave in listOf<VibeMemory.() -> Unit>({ openProject("other", "p") }, { showCategory(VibeCategory.Git) },
            { go(VibeScreen.Projects) }, { closePopup() }, { go(VibeScreen.Home) })) {
            val view = view(client)
            val review = view.compare()
            view.leave()
            assertNull(view.setupImport)
            view.applyImport(review)
        }
        assertTrue(client.requests.isEmpty())
        val offline = view(client)
        offline.setupImport = SetupImport()
        offline.unbind("lab")
        assertTrue(offline.overview.imports.isEmpty())
        show(offline) { assertTrue(t("vibe.offline") in it.texts()) }
    }

    @Test fun notReadyKeepsTheComparisonUntilRevalidatedAndExplicitlyAppliedAgain() {
        val attempts = mutableListOf<Long>()
        val client = object : ClientConnection by client() {
            override fun vibeRequest(version: Long, command: String): String {
                attempts += version
                if (attempts.size == 1) throw VibeRequestRejected("NotReady")
                return "retry"
            }
        }
        val view = view(client)
        val review = view.compare()
        val shown = review.source
        review.scroll.dispatchRawDelta(200f)
        view.applyImport(review)
        view.applyImport(review)
        assertSame(review, view.importRecheck("lab"))
        assertNull(view.importRecheck("other"))
        assertSame(shown, review.source)
        assertEquals(0, review.scroll.value)
        assertTrue(review.problem.isEmpty() && view.warning.isEmpty() && !view.overview.busy)
        show(view) { nodes ->
            assertTrue(t("vibe.busy") in nodes.texts())
            assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
        }
        view.accept("lab", state.copy(version = 6))
        view.applyImport(review)
        view.update { source { copy(ready = false, notice = t("vibe.import_blocked"),
            items = items.map { it.copy(error = t("vibe.model_error")) }) } }
        show(view) { nodes ->
            assertTrue(t("vibe.import_blocked") in nodes.texts() && t("vibe.model_error") in nodes.texts())
            assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
        }
        view.applyImport(review)
        view.update { copy(imports = state.imports) }
        assertEquals(shown, review.source)
        assertEquals(listOf(7L), attempts)
        view.applyImport(review)
        view.applyImport(review)
        assertEquals(listOf(7L, 9L), attempts)
        assertEquals("retry", review.receipt)
        view.accept("lab", state.copy(version = 9, ack = "retry"))
        assertTrue(view.setupImport!!.saving)
        view.update { copy(busy = false, ack = "retry") }
        assertNull(view.setupImport)
    }

    @Test fun recheckingAllowsAnUnchangedVersionButNeverRevivesAnotherTargetOrToken() {
        var attempts = 0
        val connection = client()
        val client = object : ClientConnection by connection {
            override fun vibeRequest(version: Long, command: String): String {
                attempts++
                throw VibeRequestRejected("NotReady")
            }
        }
        val view = view(client)
        val review = view.compare()
        connection.status.value = ConnectionStatus(Phase.Ready, checking = true)
        show(view) { nodes ->
            assertTrue(t("vibe.busy") in nodes.texts())
            assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
        }
        view.applyImport(review)
        assertEquals(0, attempts)
        connection.status.value = ConnectionStatus(Phase.Ready)
        view.applyImport(review)
        connection.status.value = ConnectionStatus(Phase.Ready, checking = true)
        view.accept("lab", state)
        view.applyImport(review)
        assertEquals(1, attempts)
        connection.status.value = ConnectionStatus(Phase.Ready)
        view.accept("lab", state)
        assertNull(view.importRecheck("lab"))
        assertEquals(1, attempts)
        view.applyImport(review)
        assertEquals(2, attempts)
        view.update { source { copy(token = "different") } }
        view.update { copy(imports = state.imports) }
        view.applyImport(review)
        assertEquals(t("vibe.stale"), review.problem)
        val next = view.compare()
        view.applyImport(next)
        connection.generation++
        view.bind(client)
        show(view) { nodes ->
            assertTrue(t("vibe.offline") in nodes.texts())
            assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
        }
        view.accept("lab", state)
        view.applyImport(next)
        assertEquals(t("vibe.stale"), next.problem)
        assertEquals(3, attempts)
    }

    @Test fun missingReceiptsAndUnexpectedFailuresCannotReopenOrRepeatTheRequest() {
        for (failure in listOf<() -> String?>({ null }, { "" }, { error("NotReady") }, { error("code=NotReady") })) {
            var attempts = 0
            val client = object : ClientConnection by client() {
                override fun vibeRequest(version: Long, command: String): String? { attempts++; return failure() }
            }
            val view = view(client)
            val review = view.compare()
            view.applyImport(review)
            assertEquals(t("vibe.uncertain"), review.problem)
            view.update { copy(ack = "late") }
            view.applyImport(review)
            assertSame(review, view.setupImport?.review)
            assertEquals(1, attempts)
            show(view) { nodes ->
                assertTrue(t("vibe.uncertain") in nodes.texts())
                assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
            }
        }
    }

    @Test fun refusedLostOrRejectedCopiesStayVisibleAndAreNeverRepeated() {
        var asked = 0
        val refusing = object : ClientConnection by client() {
            override fun vibeRequest(version: Long, command: String): String? { asked++; throw VibeRequestRejected("StaleGeneration") }
        }
        val refused = view(refusing)
        val review = refused.compare()
        refused.applyImport(review)
        refused.update { this }
        refused.applyImport(review)
        assertEquals(1, asked)
        assertEquals(t("vibe.stale"), review.problem)
        assertFalse(refused.overview.busy)

        fun answer(text: String, change: VibeMemory.() -> Unit) = text to change
        for ((text, answer) in listOf(
            answer("host refused") { update { copy(busy = false, error = "host refused") } },
            answer("host refused") { update { copy(busy = false, ack = "request-1", error = "host refused") } },
            answer(t("vibe.uncertain")) { update { copy(busy = false, ack = "unrelated") } },
            answer(t("vibe.uncertain")) { unbind("lab") },
        )) {
            val client = client()
            val view = view(client)
            val sent = view.compare()
            view.applyImport(sent)
            view.answer()
            assertEquals(text, sent.problem)
            // Neither a late receipt nor another tap completes or repeats it.
            view.update { copy(connected = true, busy = false, ack = "request-1", error = "", imports = state.imports) }
            view.applyImport(sent)
            assertSame(sent, view.setupImport?.review)
            show(view) { nodes ->
                assertTrue(text in nodes.texts())
                assertTrue(nodes.vibeControl(t("vibe.import_apply")).config.contains(SemanticsProperties.Disabled))
            }
            assertEquals(1, client.requests.size)
        }
    }

    @Test fun smallRotatedAndLargeTextScreensKeepTheActionsAndEveryValueReachable() {
        val view = view()
        val review = view.compare()
        for ((width, height, scale) in listOf(Triple(296, 540, 1f), Triple(296, 540, 2f), Triple(616, 240, 1f), Triple(616, 288, 1.5f), Triple(900, 600, 1f))) {
            show(view, width, height, scale) { nodes ->
                val size = "$width x $height ($scale)"
                val actions = listOf("vibe.cancel", "vibe.import_apply").map { nodes.vibeControl(t(it)).boundsInRoot }
                for (it in actions) assertTrue(it.width >= 48 && it.height >= 48 && it.left >= 0 && it.right <= width && it.bottom <= height, "$size $it")
                assertFalse(actions[0].overlaps(actions[1]), size)
                val list = nodes.single { it.config.contains(SemanticsProperties.VerticalScrollAxisRange) &&
                    it.boundsInRoot.bottom <= actions[0].top && it.boundsInRoot.right > width - 8 }
                assertTrue(list.boundsInRoot.height >= 96, "$size ${list.boundsInRoot}")
                val rows = nodes.filter { t("vibe.import_next") in listOf(it).texts() }
                assertTrue(rows.isNotEmpty() && rows.all { it.size.width <= width }, size)
            }
        }
        // The page and its position belong to the view and not to one layout.
        assertSame(review, view.setupImport?.review)
    }

    @Test fun backLeavesOneLevelAtATimeInsideTheSettingsDialog() {
        val directory = java.nio.file.Files.createTempDirectory("dgl-vibe-import").toFile()
        val keys = object : KeyTools {
            override fun ed25519(): GeneratedKey = error("unused")
            override fun publicKey(credential: Credential): String = error("unused")
        }
        val model = AppModel(LocalRepository(directory), MemoryCredentialStore(), "test", keys) { _, _, _, _ -> error("unexpected connection") }
        try {
            for ((width, height) in listOf(360 to 640, 640 to 320, 960 to 640)) {
                val view = view()
                view.compare()
                val ide: @Composable () -> Unit = { view.Ide(model, {}, {}, {}) }
                fun back(title: String) = inspectVibePanel(width, height, content = ide) { nodes ->
                    assertTrue(t(title) in nodes.texts(), "$width $title")
                    nodes.named(t("common.back")).press()
                }
                back("vibe.import_project")
                assertNotNull(view.setupImport)
                assertNull(view.setupImport?.review)
                back("vibe.import_project")
                assertNull(view.setupImport)
                assertEquals(VibeScreen.Settings to VibeCategory.ModelsRoles, view.popup to view.category)
                // While the host saves there is nothing to go back to. Leaving does not repeat or undo it.
                view.applyImport(view.compare())
                inspectVibePanel(width, height, content = ide) { nodes ->
                    assertTrue(nodes.none { it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(t("common.back")) == true })
                }
                view.back()
                assertNull(view.popup)
                assertTrue(view.overview.busy)
            }
        } finally { model.close(); directory.deleteRecursively() }
    }
}
