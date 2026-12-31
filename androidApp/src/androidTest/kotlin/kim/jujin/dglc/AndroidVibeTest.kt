package kim.jujin.dglc

import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.view.accessibility.AccessibilityNodeInfo
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import kim.jujin.dglc.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kim.jujin.dglc.storage.MemoryCredentialStore
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

/** Uses the product Compose hierarchy and a memory-only host on the instrumentation APK. */
class AndroidVibeTest {
    private companion object {
        val longModel = "model-日本語-".repeat(50)
        const val toolOutput = "Read fixture\n[raw](private.rs)\n결과 日本語\n"
        val fullEntry = "Release log\n" + "한".repeat(270) + "\nHidden result"
    }
    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private class Sample(private val fixture: JSONObject, id: String = "studio", alias: String = "Mac Studio") :
        AndroidMobileInputTest.Connection(id) {
        override val host = HostProfile(id, alias, "example.test", username = "test")
        private val preview = fixture.getJSONObject("detail")
        @Volatile var lastSend: JSONObject? = null
        @Volatile var sends = 0
        @Volatile var selection: JSONObject? = null
        @Volatile var file: String? = null
        @Volatile var selectedJob: String? = null
        @Volatile var assignment: JSONObject? = null
        @Volatile var decision: JSONObject? = null
        @Volatile var restart: JSONObject? = null
        @Volatile var imported: JSONObject? = null
        @Volatile var detailReads = 0
        @Volatile var bodyReads = 0
        @Volatile var pages = 0
        @Volatile var edits = 0
        @Volatile var referenceReads = 0
        @Volatile var delayList = false
        @Volatile var archiveReads = 0
        @Volatile var resumed = 0
        /** Chats the host has put away. Only a list request or an opened chat shows them. */
        private val away = mutableMapOf<String, JSONObject>()
        @Synchronized fun putAway(project: String, id: String, name: String, completed: Double) {
            away[project] = JSONObject().put("id", id).put("name", name).put("archived", 1).put("revision", 3)
                .put("status", "done").put("lastCompletedAt", completed)
        }
        @Synchronized fun publish(change: JSONObject.() -> Unit) {
            fixture.change()
            fixture.put("version", fixture.getLong("version") + 1)
        }
        @Synchronized fun publishWhileReading() {
            fixture.put("version", fixture.getLong("version") + 1)
            fixture.put("progress", JSONObject().put("phase", "vibe.wait_permission").put("agents", "Codex"))
            fixture.getJSONArray("messages").put(JSONObject().put("role", "assistant")
                .put("streaming", true).put("body", "**未完 " + "src/한글/".repeat(80) + " [link](path"))
            fixture.getJSONArray("approvals").put(JSONObject().put("id", "new").put("kind", "permission")
                .put("body", "Read file?").put("revision", 1))
        }
        @Synchronized override fun vibeOverview(after: Long, summary: Boolean): String? {
            if (!summary) detailReads++
            return fixture.takeIf { it.getLong("version") != after }?.toString()
        }
        @Synchronized override fun vibeRequest(version: Long, command: String): String {
            val q = JSONObject(command)
            val id = (version + 1).toString()
            fixture.put("version",version+1)
            if (q.getString("op") !in setOf("references", "archivedChats")) fixture.put("ack",id)
            when (q.getString("op")) {
                "references" -> {
                    assertEquals(setOf("op"),q.keys().asSequence().toSet())
                    fixture.put("references",JSONObject().put("id",id).put("loading",delayList)
                        .put("paths",org.json.JSONArray(listOf("src/alpha.rs","src/한글 日本語.rs","docs/start.md"))))
                    referenceReads++
                }
                "archivedChats" -> {
                    assertEquals(setOf("op", "project"), q.keys().asSequence().toSet())
                    val project = q.getString("project")
                    fixture.put("archivedChats", JSONObject().put("id", id).put("project", project)
                        .put("conversations", org.json.JSONArray(listOfNotNull(away[project]))))
                    archiveReads++
                }
                "archive" -> {
                    val chat = checkNotNull(away.remove(fixture.getString("project")))
                    assertEquals(chat.getString("id"), fixture.getString("conversation"))
                    chat.put("archived", 0)
                    fixture.remove("archivedChats")
                    resumed++
                }
                "homeBody" -> {
                    assertEquals(setOf("op","seqs"),q.keys().asSequence().toSet())
                    assertEquals("[7]",q.getJSONArray("seqs").toString())
                    fixture.getJSONArray("homeEvents").getJSONObject(1)
                        .put("body",fullEntry).put("truncated",false)
                    bodyReads++
                }
                "homeOlder" -> {
                    assertEquals(1,q.length())
                    val events = fixture.getJSONArray("homeEvents")
                    val old = JSONObject(events.getJSONObject(0).toString()).put("seq",1)
                        .put("conversationName","Earlier page").put("body","Historical entry").put("kind","failed")
                    fixture.put("homeEvents",org.json.JSONArray().put(old).put(events[0]).put(events[1]))
                        .put("homeOlder",false)
                    pages++
                }
                "file" -> {
                    val name = q.getString("name")
                    file = name
                    // Like workspace.browse, return either a listing or a document.
                    // A document in a folder response would open the editor immediately.
                    val folder = preview.getString("folder")
                    val detail = when (name) {
                        "." -> JSONObject().put("folder", ".").put("entries", org.json.JSONArray()
                            .put(JSONObject().put("name", folder).put("directory", true)))
                        folder -> JSONObject().put("folder", folder).put("parent", ".")
                            .put("entries", preview.getJSONArray("entries"))
                        else -> JSONObject().put("document", preview.getJSONObject("document").put("file", name))
                    }
                    fixture.put("detail", detail)
                }
                "task" -> selectedJob = q.getString("task")
                "decide" -> {
                    decision = q
                    fixture.put("approvals",org.json.JSONArray())
                    fixture.put("progress", JSONObject().put("phase", "vibe.working").put("agents", "Codex")
                        .put("animated", true).put("started", System.currentTimeMillis() / 1000.0))
                }
                "stop" -> fixture.put("status","stopped").remove("progress")
                "restart" -> restart = q
                "save" -> fixture.getJSONObject("detail").getJSONObject("document")
                    .put("revision",id).put("text",q.getString("text"))
                "model" -> {
                    edits++
                    if (q.getString("picker").startsWith("task:")) {
                        assignment = q
                        val id = q.getString("picker").removePrefix("task:")
                        val jobs = fixture.getJSONArray("tasks")
                        val job = (0 until jobs.length()).map { jobs.getJSONObject(it) }.single { it.getString("id") == id }
                        job.put("profile", q.getJSONObject("profile"))
                        val ticket = fixture.getJSONArray("approvals").getJSONObject(0)
                        ticket.put("revision", ticket.getInt("revision") + 1)
                    }
                }
                "orchestrate", "autoArchive" -> edits++
                "importSettings" -> {
                    imported = q
                    val projects = fixture.getJSONArray("projects")
                    projects.getJSONObject(0).getJSONObject("settings")
                        .put("main", JSONObject().put("agent", "Claude").put("model", "Sonnet").put("effort", "low"))
                    fixture.put("imports", org.json.JSONArray())
                }
                "snapshot" -> {
                    selection = q
                    val project = q.getString("project")
                    val chat = if (q.optBoolean("latest")) {
                        val summaries = fixture.getJSONArray("summaries")
                        (0 until summaries.length()).asSequence().map { summaries.getJSONObject(it) }
                            .firstOrNull { it.getString("project") == project }?.getString("conversation").orEmpty()
                    } else q.optString("conversation", "0")
                    if (delayList) fixture.optJSONObject("references")?.put("loading", false)
                    else fixture.remove("references")
                    fixture.put("project", project).put("conversation", chat)
                    away[project]?.takeIf { it.getString("id") == chat }?.let { old ->
                        // The runner sends an opened chat with the others, still marked as archived.
                        fixture.put("conversations", org.json.JSONArray().put(old)).put("status", "done").put("run", "")
                        fixture.remove("progress")
                        for (key in listOf("approvals", "tasks", "messages")) fixture.put(key, org.json.JSONArray())
                    }
                    if (fixture.getString("conversation").isEmpty()) {
                        fixture.put("status","").put("run","")
                        fixture.remove("progress")
                        for (key in listOf("approvals","tasks","messages")) fixture.put(key, org.json.JSONArray())
                    }
                }
                "send" -> {
                    lastSend = q
                    sends++
                    fixture.put("status","running").put("run","first-run").put("progress", JSONObject()
                        .put("phase", "vibe.preparing").put("agents", "Codex").put("animated", true))
                    if (fixture.getString("conversation").isEmpty()) {
                        val initial = q.getJSONObject("initial")
                        fixture.getJSONArray("conversations").put(JSONObject().put("id",id).put("name","New request")
                            .put("profile",initial.getJSONObject("profile"))
                            .put("orchestrate",initial.getInt("orchestrate")))
                        fixture.put("conversation",id)
                    }
                    fixture.getJSONArray("messages").put(JSONObject().put("seq",version + 20).put("role","user").put("body",q.getString("text")))
                }
            }
            return id
        }
    }
    private fun find(n: AccessibilityNodeInfo?, value: String, clickable: Boolean = false): AccessibilityNodeInfo? {
        n ?: return null
        if (n.text?.toString()==value || n.contentDescription?.toString()==value) {
            if (!clickable) return n
            generateSequence(n) { it.parent }.firstOrNull { it.isClickable && it.isEnabled }?.let { return it }
        }
        for (i in 0 until n.childCount) find(n.getChild(i),value,clickable)?.let { return it }
        return null
    }
    private fun editable(root: AccessibilityNodeInfo?): AccessibilityNodeInfo? {
        root ?: return null
        if (root.isEditable && root.isEnabled) return root
        for (i in 0 until root.childCount) editable(root.getChild(i))?.let { return it }
        return null
    }
    private fun typeInEditor(value: String) {
        val automation = instrumentation.uiAutomation
        automation.clearCache()
        val field = checkNotNull(editable(automation.rootInActiveWindow))
        field.performAction(AccessibilityNodeInfo.ACTION_CLICK)
        val args = android.os.Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, value)
        }
        assertTrue(field.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args))
        instrumentation.waitForIdleSync()
    }
    /** Starts and ends on the Models & roles settings. */
    private fun checkSetupImport(scenario: ActivityScenario<MainActivity>, sample: Sample, back: () -> Boolean) {
        val main = JSONObject().put("agent", "Codex").put("model", "gpt-5").put("effort", "high")
        val next = JSONObject().put("agent", "Claude").put("model", "Sonnet").put("effort", "low")
        fun item(kind: String, name: String, state: String, current: Any, next: Any) = JSONObject().put("kind", kind)
            .put("name", name).put("state", state).put("current", current).put("next", next).put("error", "")
        sample.publish {
            put("imports", org.json.JSONArray().put(JSONObject().put("project", "1").put("name", "Dashboard")
                .put("path", "/work/Dashboard").put("token", "compared").put("ready", true).put("notice", "")
                .put("items", org.json.JSONArray().put(item("main", "", "changed", main, next))
                    .put(item("role", "UX", "removed", next, JSONObject.NULL))
                    .put(item("fallback", "1", "added", JSONObject.NULL, next))
                    .put(item("level", "", "changed", 1, 2)))))
        }
        awaitNode(t("vibe.import_project"), true)
        awaitNode("/work/Dashboard", true)
        awaitNode(t("vibe.import_removed"))
        capture("import")
        if (InstrumentationRegistry.getArguments().getString("dgl.vibe.rotate") == "true") {
            var original = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            scenario.onActivity {
                original = it.requestedOrientation
                it.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            }
            try {
                awaitOrientation(Configuration.ORIENTATION_LANDSCAPE)
                awaitNode("/work/Dashboard")
                awaitNode(t("vibe.import_apply"))
                capture("import-landscape")
            } finally { scenario.onActivity { it.requestedOrientation = original } }
            awaitOrientation(Configuration.ORIENTATION_PORTRAIT)
        }
        awaitNode(t("vibe.import_apply"))
        // Back returns to the projects and then to the settings, and changes nothing.
        back()
        awaitNode("/work/Dashboard")
        instrumentation.uiAutomation.clearCache()
        assertNull(find(instrumentation.uiAutomation.rootInActiveWindow, t("vibe.import_apply")))
        back()
        awaitNode(t("vibe.add_role"))
        assertNull(sample.imported)
        awaitNode(t("vibe.import_project"), true)
        awaitNode("/work/Dashboard", true)
        awaitNode(t("vibe.import_apply"), true)
        awaitNode("${t("vibe.main")}  Claude · Sonnet · low")
        val sent = checkNotNull(sample.imported)
        assertEquals(setOf("op", "source", "token", "confirmed"), sent.keys().asSequence().toSet())
        assertEquals("1", sent.getString("source"))
        assertEquals("compared", sent.getString("token"))
        assertTrue(sent.getBoolean("confirmed"))
    }
    private val wideWorkspace get() = with(instrumentation.targetContext.resources.configuration) {
        screenWidthDp >= 840 && screenHeightDp >= 440
    }

    private fun checkIdeTools(scenario: ActivityScenario<MainActivity>, sample: Sample) {
        val wide = wideWorkspace
        // Settings already show both columns at 680dp, before the workspace switches to tabs.
        val narrowSettings = instrumentation.targetContext.resources.configuration.screenWidthDp < 680
        val back = { instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK) }
        if (!wide) awaitNode(t("common.more"),true)
        awaitNode(t("vibe.setup"),true)
        awaitNode(t("vibe.agent_connections"))
        if (narrowSettings) awaitNode(t("vibe.agent_connections"),true)
        awaitNode("Codex")
        capture("settings")
        if (narrowSettings) back()
        awaitNode(t("vibe.models_roles"), true)
        checkSetupImport(scenario, sample, back)
        back()
        if (narrowSettings) {
            awaitNode(t("vibe.models_roles"))
            back()
        }
        awaitNode(t("vibe.approval")+" 1")
        if (wide) {
            awaitNode(t("vibe.logs"),true)
            awaitNode(t("vibe.filter"))
            awaitNode(t("vibe.logs"),true)
            val twoColumns = instrumentation.targetContext.resources.configuration.screenWidthDp < 1200
            if (twoColumns) {
                awaitNode(t("vibe.files"),true)
                awaitNode("src")
            }
            awaitNode(t("vibe.tasks"),true)
            awaitNode(t("vibe.graph") + "  ·  " + t("vibe.round") + " 1")
            awaitNode(t("vibe.tasks"),true)
            if (twoColumns) {
                awaitNode("src")
                awaitNode(t("vibe.files"),true)
            }
        }
        if (InstrumentationRegistry.getArguments().getString("dgl.vibe.ime")=="true")
            awaitNode("연결 복구 · セッション")
    }

    private fun checkProjectSheet() {
        val automation = instrumentation.uiAutomation
        awaitNode("DGL · Mac Studio", true)
        val newChat = t("vibe.new")
        awaitNode("$newChat · Dashboard · Mac Studio")
        capture("projects")
        automation.clearCache()
        val root = automation.rootInActiveWindow
        val minTouch = (48 * instrumentation.targetContext.resources.displayMetrics.density).toInt()
        fun bounds(label: String): android.graphics.Rect {
            val node = checkNotNull(find(root, label, true)) { label }
            val rect = android.graphics.Rect().also { node.getBoundsInScreen(it) }
            assertTrue("$label $rect", node.isVisibleToUser && rect.width() >= minTouch && rect.height() >= minTouch)
            return rect
        }
        for (label in listOf("DGL · Mac Studio", "Dashboard · Mac Studio")) {
            val project = bounds(label)
            val start = bounds("$newChat · $label")
            assertTrue(project.right <= start.left && start.centerY() in project.top..project.bottom)
            assertTrue(start.right <= bounds("${t("vibe.project_actions")} · $label").left)
        }
        assertTrue(bounds("DGL · Mac Studio").bottom <= bounds("Reconnect after sleep").top)
        automation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
        awaitNode(t("vibe.approval") + " 1")
    }

    private fun writeAndHideKeyboard(scenario: ActivityScenario<MainActivity>, value: String) {
        typeInEditor(value)
        awaitNode(value)
        Thread.sleep(400)
        scenario.onActivity { it.window.insetsController?.hide(android.view.WindowInsets.Type.ime()) }
        Thread.sleep(400)
    }

    private fun checkProjectDraft(scenario: ActivityScenario<MainActivity>, sample: Sample) {
        val wide = wideWorkspace
        val automation = instrumentation.uiAutomation
        val project = "DGL · Mac Studio"
        fun openProjectList() {
            val menu = "${t("vibe.project_actions")} · $project"
            automation.clearCache()
            if (find(automation.rootInActiveWindow, menu, true) == null)
                awaitNode(if (wide) t("vibe.projects") else project, true)
            awaitNode(menu)
        }
        fun selectName(from: String, to: String) {
            awaitNode(from, true)
            awaitNode(if (wide) t("vibe.manage_projects") else "${t("vibe.new")} · $to")
            awaitNode(to, true)
        }
        openProjectList()
        awaitNode(if (wide) "＋ ${t("vibe.new")}" else "${t("vibe.new")} · $project", true)
        awaitNode(t("vibe.first_message"))
        val first = "작성 중인 첫 요청 · 下書き"
        writeAndHideKeyboard(scenario, first)
        openProjectList()
        awaitNode("Improve login errors", true)
        awaitNode(t("vibe.expand_draft"))
        assertEquals("1", sample.selection?.getString("conversation"))
        assertFalse(checkNotNull(sample.selection).getBoolean("latest"))
        automation.clearCache()
        assertNotEquals(first, checkNotNull(editable(automation.rootInActiveWindow)).text?.toString())
        val other = "Dashboard · Mac Studio"
        selectName(project, other)
        awaitNode(other)
        assertEquals("1", sample.selection?.getString("project"))
        assertTrue(checkNotNull(sample.selection).getBoolean("latest"))
        selectName(other, project)
        awaitNode(first)
        val request = checkNotNull(sample.selection)
        assertEquals("0", request.getString("project"))
        assertEquals("", request.getString("conversation"))
        assertFalse(request.getBoolean("latest"))
        assertEquals(0, sample.sends)
    }

    /** Another project's archive is only a page over the open chat until one of its chats is chosen. */
    private fun checkArchive(scenario: ActivityScenario<MainActivity>, sample: Sample) {
        val automation = instrumentation.uiAutomation
        val phone = !wideWorkspace
        val back = { automation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK) }
        fun visible(label: String): Boolean {
            automation.clearCache()
            return find(automation.rootInActiveWindow, label) != null
        }
        val draft = "보관 전 초안 · 下書き"
        writeAndHideKeyboard(scenario, draft)
        fun openMenu(label: String) {
            if (!visible("${t("vibe.project_actions")} · $label"))
                awaitNode(if (phone) "DGL · Mac Studio" else t("vibe.projects"), true)
            awaitNode("${t("vibe.project_actions")} · $label", true)
        }
        val opened = sample.selection
        openMenu("Dashboard · Mac Studio")
        awaitNode(t("vibe.auto_archive"), true)
        awaitNode(t("common.cancel"), true)
        assertSame(opened, sample.selection)
        assertEquals(0, sample.edits)
        openMenu("Dashboard · Mac Studio")
        awaitNode(t("vibe.archived_chats"), true)
        awaitNode("Old release notes")
        capture("archive")
        scenario.recreate()
        awaitNode("Old release notes")
        assertTrue(sample.archiveReads >= 1)
        assertSame("Listing archived chats must not open their project", opened, sample.selection)
        assertEquals(0, sample.sends)
        val row = android.graphics.Rect()
        automation.clearCache()
        checkNotNull(find(automation.rootInActiveWindow, "Old release notes", true)).getBoundsInScreen(row)
        assertTrue("$row", row.height() >= (48 * instrumentation.targetContext.resources.displayMetrics.density).toInt())
        awaitNode(t("common.close"), true)
        if (phone && visible("${t("vibe.new")} · Dashboard · Mac Studio")) back()
        awaitNode(draft)

        openMenu("Dashboard · Mac Studio")
        awaitNode(t("vibe.archived_chats"), true)
        awaitNode("Old release notes", true)
        awaitNode(t("vibe.resume"))
        assertEquals("1", sample.selection?.getString("project"))
        assertEquals("old", sample.selection?.getString("conversation"))
        capture("archived-chat")
        automation.clearCache()
        assertNull(editable(automation.rootInActiveWindow))
        assertNull(find(automation.rootInActiveWindow, t("vibe.expand_draft"), true))
        assertNull("An archived chat offers no send", find(automation.rootInActiveWindow, t("vibe.send"), true))
        awaitNode(t("vibe.resume"), true)
        repeat(50) { if (sample.resumed == 0 || visible(t("vibe.resume"))) Thread.sleep(70) }
        assertEquals(1, sample.resumed)
        awaitNode(t("vibe.expand_draft"))
        writeAndHideKeyboard(scenario, "이어 쓸 내용")
        automation.clearCache()
        assertNull(find(automation.rootInActiveWindow, t("vibe.resume")))
        assertNotNull(find(automation.rootInActiveWindow, t("vibe.send"), true))
        assertEquals(0, sample.sends)
    }

    private fun checkPhoneNavigation() {
        val resources = instrumentation.targetContext.resources
        val config = resources.configuration
        if (config.screenWidthDp !in 320..599 || config.screenHeightDp < 540) return
        val automation = instrumentation.uiAutomation
        automation.clearCache()
        val root = automation.rootInActiveWindow
        val minTouch = (48 * resources.displayMetrics.density).toInt()
        val items = listOf("vibe.chat", "vibe.files", "vibe.diff", "vibe.tasks", "vibe.shell") +
            (if (config.screenWidthDp >= 480) listOf("vibe.logs") else emptyList()) + "common.more"
        val bounds = items.map { label ->
            // Compose exposes the current tab as selected without a redundant click action.
            val text = checkNotNull(find(root, t(label))) { label }
            val node = generateSequence(text) { it.parent }.firstOrNull {
                it.isEnabled && if (label == "vibe.chat") it.isSelected else it.isClickable
            } ?: error("Missing tab state for $label ($text)")
            val rect = android.graphics.Rect().also { node.getBoundsInScreen(it) }
            assertTrue("$label $rect", node.isVisibleToUser && rect.width() >= minTouch && rect.height() >= minTouch)
            rect
        }
        for ((left, right) in bounds.zipWithNext()) {
            assertEquals(left.top, right.top)
            assertEquals(left.bottom, right.bottom)
            assertTrue(left.right <= right.left)
        }
        awaitNode(t("common.more"), true)
        for (label in listOf("vibe.projects", "vibe.usage", "vibe.setup", "vibe.home")) awaitNode(t(label))
        if (config.screenWidthDp < 480) awaitNode(t("vibe.logs"))
        automation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
        awaitNode(t("vibe.approval") + " 1")
    }

    private fun checkKeyboard(scenario: ActivityScenario<MainActivity>, name: String = "ime") {
        val ime = android.view.WindowInsets.Type.ime()
        val minTouch = (48 * instrumentation.targetContext.resources.displayMetrics.density).toInt()
        scenario.onActivity { it.window.insetsController?.show(ime) }
        Thread.sleep(450)
        var last = "IME not visible"
        repeat(70) {
            var top = 0
            scenario.onActivity {
                val root = it.window.decorView
                val insets = root.rootWindowInsets
                val origin = IntArray(2)
                root.getLocationOnScreen(origin)
                if (insets?.isVisible(ime) == true) top = origin[1] + root.height - insets.getInsets(ime).bottom
            }
            if (top > 0) {
                val automation = instrumentation.uiAutomation
                automation.clearCache()
                val root = automation.rootInActiveWindow
                val field = editable(root)
                val controls = listOf(field, find(root, t("vibe.stop"), clickable = true))
                val bounds = controls.map { node -> android.graphics.Rect().also { node?.getBoundsInScreen(it) } }
                last = "IME top=$top minTouch=$minTouch focus=${field?.isFocused} visible=${controls.map { it?.isVisibleToUser }} bounds=$bounds"
                if (field?.isFocused == true && controls.all { it?.isVisibleToUser == true } && bounds.all { rect ->
                    rect.width() >= minTouch && rect.height() >= minTouch && rect.bottom <= top
                }) {
                    capture(name)
                    return
                }
            }
            Thread.sleep(80)
        }
        error("The composer and stop action must both remain above the keyboard ($last)")
    }
    private fun awaitOrientation(orientation: Int) {
        runBlocking {
            withTimeout(5000) {
                while (instrumentation.targetContext.resources.configuration.orientation != orientation) delay(50)
            }
        }
        instrumentation.waitForIdleSync()
    }
    private fun rotateDraft(scenario: ActivityScenario<MainActivity>, draft: String) {
        var original = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        scenario.onActivity {
            original = it.requestedOrientation
            it.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
        }
        fun waitFor(orientation: Int) {
            awaitOrientation(orientation)
            awaitNode(draft)
        }
        try {
            waitFor(Configuration.ORIENTATION_LANDSCAPE)
            checkKeyboard(scenario, "ime-landscape")
        } finally {
            scenario.onActivity { it.requestedOrientation = original }
        }
        waitFor(Configuration.ORIENTATION_PORTRAIT)
        checkKeyboard(scenario, "ime-return")
    }
    private fun awaitNode(label: String, click: Boolean = false, starting: Boolean = false) {
        var dismissed = false
        repeat(90) {
            instrumentation.uiAutomation.clearCache()
            val root = instrumentation.uiAutomation.rootInActiveWindow
            // A fresh AVD may show the notification prompt over the first frame.
            // Back dismisses it without granting or denying the permission.
            if (starting && !dismissed && root?.packageName?.toString()?.endsWith(".permissioncontroller") == true) {
                dismissed = instrumentation.uiAutomation.performGlobalAction(
                    android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
            }
            val node = find(root,label,click)
            if (!click && node!=null) return
            if (node?.performAction(AccessibilityNodeInfo.ACTION_CLICK)==true) {
                instrumentation.waitForIdleSync()
                Thread.sleep(220)
                return
            }
            Thread.sleep(70)
        }
        error("Missing Vibe control $label")
    }
    private fun capture(name: String) {
        instrumentation.waitForIdleSync()
        Thread.sleep(380)
        val bitmap = checkNotNull(instrumentation.uiAutomation.takeScreenshot())
        File(instrumentation.targetContext.cacheDir, "vibe-$name.png").outputStream().use {
            assertTrue(bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG,100,it))
        }
        bitmap.recycle()
    }
    private fun answerDesktopQuestion() {
        awaitNode(t("vibe.approval") + " 1", true)
        awaitNode("${t("vibe.question")}  Codex")
        capture("ssh-question")
        awaitNode(t("vibe.answer"), true)
        awaitNode(t("common.cancel"))
        typeInEditor("new.txt")
        awaitNode(t("vibe.answer"), true)
        // The question goes away before the worker posts the tool permission.
        // An intermediate count of zero does not mean the task has finished.
        awaitNode("${t("vibe.permission")}  Codex")
        capture("ssh-permission")
        awaitNode(t("vibe.approve"), true)
        awaitNode(t("vibe.tasks") + " 1/1")
        awaitNode("new.txt")
        awaitNode(t("vibe.approved"))
        awaitNode("direct answer")
        capture("ssh-result")
    }

    // Optional second pass against the disposable OpenSSH/tmux host. Credentials
    // never reach the app settings or the device key store.
    private fun connected(scenario: ActivityScenario<MainActivity>, app: AppModel) {
        val file = File(instrumentation.targetContext.cacheDir,"integration.json")
        val data = JSONObject(file.readText())
        val host = HostProfile("vibe-test", "SSH fixture", "127.0.0.1", data.getInt("port"),
            data.getString("user"), AuthKind.PrivateKey)
        val secrets = MemoryCredentialStore()
        secrets.write(host.credentialRef, Credential(privateKey=data.getString("key")))
        val local = MutableStateFlow(LocalState())
        val client = RustClientConnection(host,secrets,local) { update -> local.value = update(local.value) }
        try {
            client.connect()
            val key = runBlocking { withTimeout(15_000) { client.trustRequest.first { it!=null } } }
            assertEquals(data.getString("fingerprint"),key?.fingerprint)
            client.trust()
            scenario.onActivity {
                app.connections.value = listOf(client)
                app.selected.value = client
            }
            // Retrace the same editor and review history at every window width.
            repeat(5) {
                instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
                Thread.sleep(260)
            }
            awaitNode("Review reconnection")
            capture("ssh-home")
            awaitNode("Review reconnection",true)
            if (InstrumentationRegistry.getArguments().getString("dgl.vibe.handoff") == "true") {
                answerDesktopQuestion()
            }
            awaitNode(t("vibe.approval")+" 0")
            capture("ssh-chat")
            awaitNode(t("vibe.files"),true)
            awaitNode("connection.rs",true)
            awaitNode(t("common.edit"))
            capture("ssh-read")
            awaitNode(t("common.edit"),true)
            awaitNode(t("common.save"))
            capture("ssh-edit")
            typeInEditor("// Checked on API 36\nfn reconnect() {}\n")
            awaitNode(t("common.save"),true)
            awaitNode(t("common.edit"))
            capture("ssh-saved")
            awaitNode(t("vibe.shell"),true)
            awaitNode(t("vibe.terminal"),true)
            // The native connection can be Ready before the terminal has bound its
            // WebView. Wait for the actual project tab and the first presentation.
            val tab = checkNotNull(app.selected.value)
            runBlocking {
                withTimeout(15_000) {
                    tab.session.first { it != null }
                    var readySince = 0L
                    while (true) {
                        val now = android.os.SystemClock.elapsedRealtime()
                        val ready = tab.status.value.let { it.phase == Phase.Ready && it.acceptsInput && !it.presenting }
                        if (!ready || app.selected.value !== tab) readySince = 0L
                        else if (readySince == 0L) readySince = now
                        else if (now - readySince >= 1_000) break
                        delay(50)
                    }
                }
            }
            tab.input("printf 'Vibe %s\\n' ready\r".encodeToByteArray())
            Thread.sleep(600)
            capture("ssh-terminal")
        } finally { client.close() }
    }

    private fun firstMessage(sample: Sample) {
        val newChat = if (wideWorkspace) "＋ ${t("vibe.new")}" else "${t("vibe.new")} · DGL · Mac Studio"
        fun start() {
            val automation = instrumentation.uiAutomation
            automation.clearCache()
            if (find(automation.rootInActiveWindow,newChat,true) == null) {
                if (find(automation.rootInActiveWindow, t("vibe.projects"), true) == null)
                    awaitNode(t("common.more"),true)
                awaitNode(t("vibe.projects"),true)
            }
            awaitNode(newChat,true)
        }
        start()
        awaitNode(t("vibe.send"))
        awaitNode("Codex · gpt-5 · high",true)
        awaitNode("low",true)
        awaitNode("Codex · gpt-5 · low")
        awaitNode(t("vibe.orchestrate"),true)
        awaitNode(t("vibe.team_cost"))
        awaitNode("0  ${t("vibe.level_0")}",true)
        instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
        awaitNode("${t("vibe.team")} ${t("vibe.level_0")}")
        capture("first-message")
        typeInEditor("첫 요청")
        awaitNode(t("vibe.send"),true)
        awaitNode("New request")
        awaitNode(t("vibe.preparing") + "  ·  Codex")
        val q = checkNotNull(sample.lastSend)
        assertEquals(0,sample.edits)
        assertEquals("첫 요청",q.getString("text"))
        assertEquals("low",q.getJSONObject("initial").getJSONObject("profile").getString("effort"))
        assertEquals(0,q.getJSONObject("initial").getInt("orchestrate"))
        instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
        Thread.sleep(400)
        start()
        awaitNode("Codex · gpt-5 · high")
        awaitNode("${t("vibe.team")} 1 · ${t("vibe.level_1")}")
    }

    private fun checkHomeLogs(app: AppModel, studio: Sample, build: Sample) {
        val first = "Mac Studio · Dashboard · Release checks"
        val second = "Build · API Server · Connection test"
        awaitNode(t("vibe.home_logs"),true)
        awaitNode(second)
        awaitNode(first)
        capture("home-logs")
        assertEquals(0,studio.detailReads + build.detailReads)
        assertEquals(listOf(studio,build),app.connections.value)
        assertFalse("offline" in app.hostProbes.value)
        if (InstrumentationRegistry.getArguments().getString("dgl.vibe.dock")=="true") {
            awaitNode(t("vibe.close_panel"),true)
            instrumentation.uiAutomation.clearCache()
            assertNull(find(instrumentation.uiAutomation.rootInActiveWindow,second))
            awaitNode(t("vibe.home_logs"),true)
        }
        awaitNode(t("vibe.problems"),true)
        awaitNode(t("vibe.filter"),true)
        awaitNode(t("common.ok"))
        typeInEditor("hidden RESULT")
        awaitNode(t("common.ok"),true)
        awaitNode(first)
        awaitNode(t("vibe.log_full"),true)
        awaitNode(fullEntry)
        capture("log-detail")
        awaitNode(t("vibe.copy"),true)
        val clipboard = instrumentation.targetContext.getSystemService(android.content.ClipboardManager::class.java)
        assertEquals(fullEntry,clipboard.primaryClip?.getItemAt(0)?.text?.toString())
        awaitNode(t("common.close"),true)
        assertEquals(1,studio.bodyReads)
        assertEquals(0,build.bodyReads)
        awaitNode(t("vibe.log_reset"),true)
        awaitNode(t("vibe.more"),true)
        awaitNode(t("vibe.filter"),true)
        awaitNode(t("common.ok"))
        typeInEditor("Historical")
        awaitNode(t("common.ok"),true)
        awaitNode("Mac Studio · DGL · Earlier page")
        assertEquals(1,studio.pages)
        assertEquals(0,build.pages)
        assertEquals(0,studio.detailReads + build.detailReads)
        assertNull(studio.selection)
        assertNull(build.selection)
        awaitNode(t("vibe.log_reset"),true)
        awaitNode(t("vibe.log_latest"),true)
        awaitNode(t("vibe.history"),true)
        awaitNode(second)
        assertFalse("offline" in app.hostProbes.value)
        fun select(label: String, sample: Sample, project: String, chat: String, subtitle: String) {
            awaitNode(label,true)
            awaitNode(subtitle)
            val request = checkNotNull(sample.selection)
            assertEquals(project,request.getString("project"))
            assertEquals(chat,request.getString("conversation"))
            assertFalse(request.getBoolean("latest"))
            awaitNode(t("vibe.previous"),true)
            awaitNode(label)
        }
        select(first,studio,"1","3","Dashboard · Mac Studio")
        assertNull(build.selection)
        select(second,build,"2","4","API Server · Build")
        assertTrue(studio.writes.isEmpty() && build.writes.isEmpty())
    }

    private fun checkReferences(scenario: ActivityScenario<MainActivity>, sample: Sample) {
        val automation = instrumentation.uiAutomation
        fun select(from: Int, to: Int) {
            automation.clearCache()
            val field = checkNotNull(editable(automation.rootInActiveWindow))
            assertTrue(field.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, android.os.Bundle().apply {
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, from)
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, to)
            }))
            instrumentation.waitForIdleSync()
        }
        val path = "src/한글 日本語.rs"
        typeInEditor("😀 old 끝")
        awaitNode("😀 old 끝")
        select(3, 6)
        awaitNode(t("vibe.reference"), true)
        awaitNode("src/alpha.rs")
        instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_ESCAPE)
        awaitNode("😀 old 끝")
        awaitNode(t("vibe.reference"), true)
        awaitNode("src/alpha.rs")
        instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_DOWN)
        awaitNode(path)
        capture("reference")
        instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_ENTER)
        awaitNode("😀 @\"$path\" 끝")
        for ((prefix, word, committed) in listOf(Triple("draft @", "にほん", "日本語"), Triple("draft @src/", "한그", "한글"))) {
            typeInEditor(prefix)
            awaitNode("src/alpha.rs")
            val before = sample.referenceReads
            // Keep one simulated keyboard operation on the main thread. The system
            // keyboard can finish another connection's composition between frames.
            scenario.onActivity { activity ->
                val input = checkNotNull(activity.currentFocus?.onCreateInputConnection(EditorInfo()))
                assertTrue(input.setComposingText(word.take(1), 1))
                assertTrue(input.setComposingText(word, 1))
                assertTrue(input.commitText(committed, 1))
                input.finishComposingText()
            }
            awaitNode(prefix + committed)
            awaitNode(path)
            automation.clearCache()
            assertNull(find(automation.rootInActiveWindow, "src/alpha.rs"))
            awaitNode(path, true)
            awaitNode("draft @\"$path\" ")
            assertEquals(before, sample.referenceReads)
        }
        val reads = sample.referenceReads
        sample.delayList = true
        typeInEditor("private @start")
        runBlocking { withTimeout(5000) { while (sample.referenceReads == reads) delay(25) } }
        // Deliver the old file list with an acknowledged project selection, also on split screens.
        scenario.onActivity { it.window.insetsController?.hide(android.view.WindowInsets.Type.ime()) }
        awaitNode("DGL · Mac Studio", true)
        if (wideWorkspace) awaitNode(t("vibe.manage_projects"))
        else awaitNode("${t("vibe.new")} · Dashboard · Mac Studio")
        awaitNode("Dashboard · Mac Studio", true)
        awaitNode("Dashboard · Mac Studio")
        assertEquals("1", sample.selection?.getString("project"))
        assertTrue(sample.selection?.optBoolean("latest") == true)
        automation.clearCache()
        val root = automation.rootInActiveWindow
        assertNull(find(root, "docs/start.md"))
        assertNull(find(root, "private @start"))
        if (!wideWorkspace) {
            // Open a new DGL draft directly from Dashboard, then return to the original conversation.
            awaitNode("Dashboard · Mac Studio", true)
            awaitNode("${t("vibe.new")} · DGL · Mac Studio", true)
            awaitNode("DGL · Mac Studio")
            awaitNode(t("vibe.new"))
            val request = checkNotNull(sample.selection)
            assertEquals("0", request.getString("project"))
            assertFalse(request.getBoolean("latest"))
            assertEquals("", request.getString("conversation"))
            automation.clearCache()
            assertNull(find(automation.rootInActiveWindow, "private @start"))
            awaitNode("DGL · Mac Studio", true)
            awaitNode("Reconnect after sleep", true)
            awaitNode("private @start")
        }
        assertNull(sample.lastSend)
        assertTrue(sample.writes.isEmpty())
    }

    private fun checkSend(scenario: ActivityScenario<MainActivity>, app: AppModel, sample: Sample) {
        val automation = instrumentation.uiAutomation
        val ime = android.view.WindowInsets.Type.ime()
        // Buttons take the focus, and end the composition, only outside touch mode.
        instrumentation.setInTouchMode(true)
        fun <T : Any> await(label: String, value: () -> T?): T {
            repeat(80) {
                value()?.let { return it }
                Thread.sleep(75)
            }
            error("Timed out: $label")
        }
        fun root(): AccessibilityNodeInfo? {
            automation.clearCache()
            return automation.rootInActiveWindow
        }
        fun keyboard(show: Boolean): android.graphics.Rect {
            val area = await("keyboard shown=$show") {
                var found: android.graphics.Rect? = null
                scenario.onActivity {
                    // Focusing the field shows the keyboard later, even after a request to hide it.
                    it.window.insetsController?.run { if (show) show(ime) else hide(ime) }
                    val decor = it.window.decorView
                    val insets = decor.rootWindowInsets
                    val bottom = insets.getInsets(ime).bottom
                    if (insets.isVisible(ime) == show && (bottom > 0) == show) {
                        val at = IntArray(2)
                        decor.getLocationOnScreen(at)
                        val end = at[1] + decor.height
                        found = android.graphics.Rect(at[0], end - bottom, at[0] + decor.width, end)
                    }
                }
                found
            }
            Thread.sleep(500) // Let the composer settle beside it.
            return area
        }
        fun sendButton() = await("enabled Send") {
            find(root(), t("vibe.send"), clickable = true)?.let { node ->
                android.graphics.Rect().also { node.getBoundsInScreen(it) }
            }
        }
        fun touches(x: Float, y: Float): List<android.view.MotionEvent> {
            val now = android.os.SystemClock.uptimeMillis()
            return listOf(android.view.MotionEvent.ACTION_DOWN, android.view.MotionEvent.ACTION_UP).mapIndexed { i, action ->
                android.view.MotionEvent.obtain(now, now + i * 40L, action, x, y, 0).apply {
                    source = android.view.InputDevice.SOURCE_TOUCHSCREEN
                }
            }
        }
        fun received(count: Int, text: String) {
            await("message $count") { sample.lastSend?.takeIf { sample.sends >= count } }
            await("empty draft") { editable(root())?.takeIf { it.text?.toString() == "" } }
            Thread.sleep(300)
            assertEquals(count, sample.sends)
            assertEquals(text, sample.lastSend?.getString("text"))
        }

        var count = 0
        fun sendComposing(prefix: String, shown: Boolean, taps: Int = 1) {
            typeInEditor(prefix)
            val area = keyboard(shown)
            val button = sendButton()
            if (shown) assertTrue(button.bottom <= area.top)
            // One main-thread step, or the system keyboard could finish this composition first.
            scenario.onActivity { activity ->
                val decor = activity.window.decorView
                val input = checkNotNull(activity.currentFocus?.onCreateInputConnection(EditorInfo()))
                assertTrue(input.setComposingText("확", 1))
                assertTrue(input.setComposingText("확인", 1))
                // Accessibility omits the composing range. The active draft is internal to :app.
                val vibe = AppModel::class.java.getDeclaredField("vibe").apply { isAccessible = true }.get(app)
                val drafts = vibe.javaClass.getMethod("getDrafts").invoke(vibe) as Map<*, *>
                val draft = drafts[vibe.javaClass.getMethod("getKey").invoke(vibe)] as androidx.compose.ui.text.input.TextFieldValue
                assertEquals(prefix + "확인", draft.text)
                assertEquals(androidx.compose.ui.text.TextRange(prefix.length, prefix.length + 2), draft.composition)
                assertEquals(shown, decor.rootWindowInsets.isVisible(ime))
                assertEquals(count, sample.sends)
                val at = IntArray(2)
                decor.getLocationOnScreen(at)
                repeat(taps) {
                    touches(button.exactCenterX() - at[0], button.exactCenterY() - at[1]).forEach { event ->
                        assertTrue(decor.dispatchTouchEvent(event))
                        event.recycle()
                    }
                }
            }
            received(++count, prefix + "확인")
            android.util.Log.i("AndroidVibeTest", "IME=$shown taps=$taps sends=$count text=${sample.lastSend?.getString("text")}")
        }
        sendComposing("재연결 ", shown = true)
        sendComposing("숨김 ", shown = false)
        // Test rapid double taps separately, after each single tap has been verified.
        sendComposing("중복 ", shown = true, taps = 2)
        sendComposing("중복 ", shown = false, taps = 2)

        // Type G and H on the installed keyboard. Whether it leaves a composition depends on its language
        // pack, so the cases above set one explicitly.
        typeInEditor("a ")
        val keys = keyboard(true)
        fun touch(x: Float, y: Float) = touches(x, y).forEach { event ->
            assertTrue(automation.injectInputEvent(event, true))
            event.recycle()
        }
        repeat(2) { for (x in listOf(0.45f, 0.56f)) touch(keys.left + keys.width() * x, keys.top + keys.height() * 0.5f) }
        capture("send-ime")
        val typed = await("letters from the keyboard") {
            editable(root())?.text?.toString()?.takeIf { it.length > 3 }
        }
        val send = sendButton()
        assertTrue(send.bottom <= keys.top)
        touch(send.exactCenterX(), send.exactCenterY())
        received(++count, typed)
        assertTrue(sample.writes.isEmpty())
    }

    private fun checkTasks(sample: Sample) {
        awaitNode("${t("vibe.tasks")} 0/4", true)
        val graph = "${t("vibe.graph")}  ·  ${t("vibe.round")} 1"
        val first = "1  Trace connection loss"
        awaitNode(first)
        instrumentation.uiAutomation.clearCache()
        if (find(instrumentation.uiAutomation.rootInActiveWindow, "${t("vibe.graph")} · 2  Repair retry logic") == null) {
            awaitNode(graph, true)
        }
        awaitNode("${t("vibe.graph")} · 2  Repair retry logic", true)
        assertEquals("1", sample.selectedJob)
        awaitNode(t("vibe.choose"))
        capture("tasks")
        awaitNode(first, true)
        assertEquals("0", sample.selectedJob)
        awaitNode(t("vibe.logs"), true)
        awaitNode("Search    reconnect")
        instrumentation.uiAutomation.clearCache()
        assertNull(find(instrumentation.uiAutomation.rootInActiveWindow, "Edit    src/model.rs"))
        awaitNode(t("vibe.previous"), true)
        awaitNode(t("vibe.choose"), true)
        awaitNode("low", true)
        awaitNode(t("vibe.choose"))
        val request = checkNotNull(sample.assignment)
        assertEquals("task:0", request.getString("picker"))
        assertEquals("proposal", request.getString("approval"))
        assertEquals(7, request.getInt("revision"))
        assertEquals("low", request.getJSONObject("profile").getString("effort"))
        awaitNode(t("vibe.approve"), true)
        val decision = checkNotNull(sample.decision)
        assertEquals("proposal", decision.getString("approval"))
        assertEquals(8, decision.getInt("revision"))
        assertTrue(decision.getBoolean("answer"))
        assertTrue(sample.writes.isEmpty())
    }

    private fun prepareMessages(data: JSONObject) {
        val sample = instrumentation.context.assets.open("vibe-message.json").bufferedReader().use { JSONObject(it.readText()) }
        val rows = org.json.JSONArray()
        for (i in 1..1500) rows.put(JSONObject().put("seq", i).put("role", "user").put("body", "History $i 한글 日本語"))
        rows.put(JSONObject().put("seq", 1501).put("role", "tool").put("body", toolOutput))
        rows.put(sample.put("seq", 1502))
        data.put("messages", rows).put("approvals", org.json.JSONArray())
        data.getJSONArray("conversations").getJSONObject(0).put("profile", JSONObject().put("model", longModel))
        val job = JSONObject().put("id", "body-job").put("kind", "main").put("status", "done")
            .put("blocks", sample.getJSONArray("blocks")).put("links", sample.getJSONArray("links"))
            .put("result", sample.getString("body"))
        data.put("tasks", org.json.JSONArray().put(job))
    }

    private fun checkMessages(scenario: ActivityScenario<MainActivity>, sample: Sample) {
        val automation = instrumentation.uiAutomation
        fun root(): AccessibilityNodeInfo {
            automation.clearCache()
            return checkNotNull(automation.rootInActiveWindow)
        }
        fun scroll(node: AccessibilityNodeInfo, action: AccessibilityNodeInfo.AccessibilityAction): Boolean {
            val container = generateSequence(node) { it.parent }.firstOrNull { it.actionList.contains(action) }
            if (container?.performAction(action.id) != true) return false
            instrumentation.waitForIdleSync()
            Thread.sleep(420)
            return true
        }
        fun visibleHistory(node: AccessibilityNodeInfo): AccessibilityNodeInfo? {
            if (node.isVisibleToUser && node.text?.startsWith("History ") == true) return node
            for (i in 0 until node.childCount) node.getChild(i)?.let { visibleHistory(it)?.let { item -> return item } }
            return null
        }
        fun bounds(node: AccessibilityNodeInfo) = android.graphics.Rect().also { node.getBoundsInScreen(it) }
        val clipboard = instrumentation.targetContext.getSystemService(android.content.ClipboardManager::class.java)
        fun copy(label: String, value: String) {
            awaitNode(t(label), true)
            assertEquals(value, clipboard.primaryClip?.getItemAt(0)?.text?.toString())
        }

        awaitNode(longModel)
        awaitNode("• 한글 and 日本語 open")
        capture("body")
        val header = checkNotNull(find(root(), "Name"))
        if (find(root(), "Total")?.isVisibleToUser != true) {
            assertTrue(scroll(header, AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_RIGHT))
        }
        awaitNode("Total")
        awaitNode("42")
        assertNull(find(root(), "ignore.rs"))
        val code = "let x = \"[skip](ignore.rs)\";\n"
        copy("vibe.copy_code", code)
        awaitNode("${t("vibe.tools")}  Read fixture", true)
        copy("vibe.copy_tool", toolOutput)
        awaitNode("${t("vibe.tools")}  Read fixture", true)
        assertNull(find(root(), t("vibe.copy_tool")))

        val draft = "작성 중 · 続ける"
        typeInEditor(draft)
        scenario.onActivity { it.window.insetsController?.hide(android.view.WindowInsets.Type.ime()) }
        Thread.sleep(450)
        val up = AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_UP
        assertTrue(scroll(checkNotNull(find(root(), "src/test.rs")), up))
        val previous = checkNotNull(visibleHistory(root()))
        assertTrue(scroll(previous, up))
        val anchor = checkNotNull(visibleHistory(root()))
        val label = anchor.text.toString()
        val y = bounds(anchor).top
        assertTrue(checkNotNull(editable(root())).isFocused)
        sample.publishWhileReading()
        awaitNode("${t("vibe.approval")} 1")
        awaitNode(t("vibe.wait_permission") + "  ·  Codex")
        instrumentation.waitForIdleSync()
        val after = root()
        assertEquals(y, bounds(checkNotNull(find(after, label))).top)
        val field = checkNotNull(editable(after))
        assertTrue(field.isFocused)
        assertEquals(draft, field.text.toString())
        assertNull(sample.lastSend)

        awaitNode("${t("vibe.tasks")} 1/1", true)
        awaitNode(t("vibe.main"), true)
        assertEquals("body-job", sample.selectedJob)
        awaitNode(t("vibe.result"))
        copy("vibe.copy_code", code)
        awaitNode("src/test.rs", true)
        assertEquals("src/test.rs", sample.file)
        assertTrue(sample.writes.isEmpty())
    }

    private fun checkRecovery(sample: Sample) {
        val automation = instrumentation.uiAutomation
        fun absent(label: String) {
            automation.clearCache()
            assertNull(find(checkNotNull(automation.rootInActiveWindow), label))
        }
        awaitNode(t("vibe.wait_answer") + "  ·  Codex", true)
        awaitNode("Which file?")
        awaitNode(t("vibe.answer"), true)
        awaitNode(t("common.cancel"))
        awaitNode("Which file?")
        typeInEditor("연결 · 日本語")
        capture("question")
        awaitNode(t("vibe.answer"), true)
        awaitNode(t("vibe.approval") + " 0")
        awaitNode(t("vibe.working") + "  ·  Codex")
        sample.publish {
            getJSONObject("progress").put("phase", "vibe.responding").put("detail", tr("vibe.response_chars", "28"))
        }
        awaitNode(t("vibe.responding") + "  ·  Codex")
        awaitNode(tr("vibe.response_chars", "28"))
        val reply = checkNotNull(sample.decision)
        assertEquals("qa", reply.getString("approval"))
        assertEquals(1, reply.getInt("revision"))
        assertEquals("연결 · 日本語", reply.getString("text"))
        assertTrue(reply.getBoolean("answer"))

        sample.publish {
            put("connected", false).put("status", "failed").put("run", "failed-run")
            put("messages", org.json.JSONArray().put(JSONObject().put("seq", 99)
                .put("role", "failed").put("body", t("vibe.interrupted"))))
        }
        awaitNode(t("vibe.offline"))
        absent(t("vibe.responding") + "  ·  Codex")
        absent(t("vibe.restart"))
        capture("offline")
        sample.publish { put("connected", true).remove("progress") }
        awaitNode(t("vibe.interrupted"))
        awaitNode(t("vibe.restart"), true)
        awaitNode(t("vibe.restart_hint"))
        capture("retry")
        awaitNode(t("common.cancel"), true)
        assertNull(sample.restart)
        awaitNode(t("vibe.restart"), true)
        awaitNode(t("vibe.restart_hint"))
        awaitNode(t("vibe.restart"), true)
        val request = checkNotNull(sample.restart)
        assertEquals("failed-run", request.getString("run"))
        assertTrue(request.getBoolean("confirmed"))
        assertNull(sample.lastSend)
        assertTrue(sample.writes.isEmpty())
    }

    @Test fun questionAndRetryRequireExplicitAnswersAfterRecovery() = runSample(logs = false, recovery = true)
    @Test fun messageAndTaskBlocksKeepScrollAndFocusDuringApproval() = runSample(logs = false, messages = true)
    @Test fun taskGraphAndListUseTheSameDetailsLogsAndApproval() = runSample(logs = false, tasks = true)
    @Test fun fileReferencesKeepTheDraftLocalAndRespectIme() = runSample(logs = false, references = true)
    @Test fun sendTouchDeliversTheComposingWordOnceWithAndWithoutTheKeyboard() = runSample(logs = false, send = true)
    @Test fun homeLogsOpenTheSourceChatOnTwoHosts() = runSample(logs = true)
    @Test fun overviewApprovalAndReadOnlyEditor() = runSample(logs = false)
    @Test fun ideToolsKeepDraftAndEditorAcrossDialogs() = runSample(logs = false, ide = true)
    @Test fun archivedChatsOpenFromTheirProjectAndResumeWithoutTouchingTheDraft() = runSample(logs = false, archive = true)
    @Test fun projectNamesReopenFirstMessagesWithoutRedirectingExplicitChats() = runSample(logs = false, projectDraft = true)

    private fun runSample(logs: Boolean, references: Boolean = false, tasks: Boolean = false, ide: Boolean = false,
                          messages: Boolean = false, recovery: Boolean = false, send: Boolean = false, archive: Boolean = false,
                          projectDraft: Boolean = false) {
        val data = instrumentation.context.assets.open("vibe.json").bufferedReader().use { JSONObject(it.readText()) }
        if (recovery) {
            data.getJSONArray("approvals").getJSONObject(0).put("kind", "question").put("body", "Which file?")
            data.put("progress", JSONObject().put("phase", "vibe.wait_answer").put("agents", "Codex"))
        }
        if (tasks) {
            data.put("status", "waiting")
            data.getJSONArray("approvals").getJSONObject(0).put("id", "proposal").put("kind", "limit")
                .put("revision", 7).put("body", "4 tasks").put("task", "planner")
            val jobs = data.getJSONArray("tasks")
            for (i in 0 until jobs.length()) jobs.getJSONObject(i).put("status", "proposed").remove("wait")
        }
        if (messages) prepareMessages(data)
        val sample = Sample(data)
        if (archive) sample.putAway("1", "old", "Old release notes", 1_700_000_000.0)
        // File responses arrive only after a file is opened. Keep the Git preview for the review test.
        data.put("detail",JSONObject(data.getJSONObject("detail").toString()).apply {
            remove("document")
            remove("folder")
            remove("entries")
        })
        val build = if (logs) {
            val other = JSONObject(data.toString())
            data.put("homeOlder",true).getJSONArray("homeEvents").getJSONObject(1)
                .put("truncated",true).put("body",fullEntry.take(240))
            val event = other.getJSONArray("homeEvents").getJSONObject(1)
                .put("project","2").put("conversation","4").put("conversationName","Connection test")
                .put("body","Verify the session after reconnecting")
            other.put("homeEvents",org.json.JSONArray().put(event)).put("summaries",org.json.JSONArray())
            for ((state,id,name) in listOf(Triple(data,"3","Release checks"),Triple(other,"4","Connection test"))) {
                state.getJSONArray("conversations").put(JSONObject().put("id",id).put("name",name))
            }
            Sample(other,"build","Build")
        } else null
        val lang = InstrumentationRegistry.getArguments().getString("language","en")
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var app: AppModel
            lateinit var previous: LocalState
            var connections = emptyList<ClientConnection>()
            var selected: ClientConnection? = null
            scenario.onActivity {
                app = (it.application as DglApplication).connections().app
                previous=app.local.value
                connections=app.connections.value
                selected=app.selected.value
                val saved = if (logs) listOf(HostProfile("offline","Offline","offline.test",username="test")) else emptyList()
                // Recreating the activity must not launch a notification permission dialog.
                app.local.value = previous.copy(hosts=saved,preferences=Preferences(vibeMode=true,vibeYolo=true,
                    keepConnectionsInBackground=false, language=lang,theme=InstrumentationRegistry.getArguments().getString("dgl.vibe.theme",if(lang=="ko") "light" else "dark")))
                app.languageChanged(lang)
                if (ide) data.put("progress", JSONObject().put("phase", "vibe.wait_permission")
                    .put("agents", "Codex").put("animated", true).put("started", System.currentTimeMillis() / 1000.0)
                    .put("detail", tr("vibe.completed_tasks", "1", "4") + "  ·  " + tr("vibe.active_tasks", "1") + " (AGY)"))
                app.connections.value = listOfNotNull(sample,build)
                app.selected.value = sample
            }
            try {
                awaitNode("Reconnect after sleep", starting = true)
                if (build != null) {
                    checkHomeLogs(app,sample,build)
                    return@use
                }
                capture("home")
                if (ide && !wideWorkspace) {
                    awaitNode("${t("vibe.home")} (experimental)", true)
                    awaitNode("${t("vibe.new")} · DGL · Mac Studio")
                    instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
                    awaitNode(t("vibe.home_logs"))
                }
                awaitNode("Reconnect after sleep",true)
                if (messages) {
                    awaitNode(t("vibe.approval")+" 0")
                    checkMessages(scenario, sample)
                    return@use
                }
                awaitNode(t("vibe.approval")+" 1")
                if (recovery) {
                    checkRecovery(sample)
                    return@use
                }
                if (archive) {
                    checkArchive(scenario, sample)
                    return@use
                }
                if (projectDraft) {
                    checkProjectDraft(scenario, sample)
                    return@use
                }
                if (tasks) {
                    checkTasks(sample)
                    return@use
                }
                if (send) {
                    checkSend(scenario, app, sample)
                    return@use
                }
                if (references) {
                    checkReferences(scenario, sample)
                    return@use
                }
                capture("chat")
                if (ide && !wideWorkspace) checkProjectSheet()
                checkPhoneNavigation()
                if (InstrumentationRegistry.getArguments().getString("dgl.vibe.first")=="true") {
                    firstMessage(sample)
                    return@use
                }
                if (InstrumentationRegistry.getArguments().getString("dgl.vibe.sheet")=="true") {
                    awaitNode(t("vibe.projects"), true)
                    awaitNode("DGL")
                    capture("projects")
                    instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
                    awaitNode(t("vibe.approval")+" 1")
                    typeInEditor("이어 쓰기 · 続ける")
                    scenario.recreate()
                    awaitNode("이어 쓰기 · 続ける")
                    capture("recreated")
                }
                if (InstrumentationRegistry.getArguments().getString("dgl.vibe.ime")=="true") {
                    val draft = "연결 복구 · セッション"
                    typeInEditor(draft)
                    awaitNode(draft)
                    checkKeyboard(scenario)
                    if (InstrumentationRegistry.getArguments().getString("dgl.vibe.rotate")=="true") {
                        rotateDraft(scenario, draft)
                    }
                    instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
                    Thread.sleep(500)
                }
                if (ide) checkIdeTools(scenario, sample)
                awaitNode(t("vibe.approval")+" 1",true)
                awaitNode(t("vibe.approve"))
                capture("approval")
                instrumentation.uiAutomation.performGlobalAction(android.accessibilityservice.AccessibilityService.GLOBAL_ACTION_BACK)
                Thread.sleep(500)
                awaitNode(t("vibe.diff")+" 2",true)
                awaitNode("M  src/connection.rs",true)
                capture("diff")
                awaitNode(t("vibe.files"),true)
                awaitNode("src",true)
                awaitNode("connection.rs",true)
                awaitNode(t("common.edit"))
                assertEquals("src/connection.rs", sample.file)
                capture("read")
                if (ide) {
                    if (wideWorkspace) {
                        awaitNode(t("vibe.chat"),true)
                        awaitNode(t("common.edit"))
                        awaitNode(t("vibe.chat"),true)
                        awaitNode(t("vibe.stop"))
                    }
                    awaitNode(t("vibe.reference_lines"),true)
                    awaitNode(t("common.edit"))
                }
                awaitNode(t("common.edit"),true)
                awaitNode(t("common.save"))
                capture("edit")
                if (InstrumentationRegistry.getArguments().getString("dgl.vibe.sheet")=="true") {
                    typeInEditor("// unsaved buffer")
                    scenario.recreate()
                    awaitNode("// unsaved buffer")
                    awaitNode(t("common.save"))
                    capture("unsaved")
                    sample.publish {
                        getJSONObject("detail").getJSONObject("document")
                            .put("revision", "external").put("text", "// changed on host")
                    }
                    awaitNode(t("vibe.changed"))
                    awaitNode(t("vibe.compare"), true)
                    awaitNode("// unsaved buffer")
                    awaitNode("// changed on host")
                    capture("conflict")
                }
                if (ide && wideWorkspace) {
                    awaitNode(t("common.cancel"),true)
                    awaitNode(t("common.close"),true)
                    awaitNode(t("vibe.stop"))
                    instrumentation.uiAutomation.clearCache()
                    val root = instrumentation.uiAutomation.rootInActiveWindow
                    assertNull(find(root,t("common.edit")))
                    assertTrue(editable(root)?.text.toString().contains("@src/connection.rs#L1"))
                }
                assertTrue(sample.writes.isEmpty())
                if (!ide && InstrumentationRegistry.getArguments().getString("dgl.vibe.fixture")=="true") {
                    connected(scenario,app)
                }
            } catch (e: Throwable) {
                capture("failure")
                throw e
            } finally {
                // Let the runtime observe the removal of the sample connections
                // before restoring the user's background service preference.
                scenario.onActivity {
                    app.selected.value=selected
                    app.connections.value=connections
                }
                instrumentation.waitForIdleSync()
                scenario.onActivity {
                    app.local.value=previous
                    app.languageChanged(previous.preferences.language)
                }
            }
        }
    }
}
