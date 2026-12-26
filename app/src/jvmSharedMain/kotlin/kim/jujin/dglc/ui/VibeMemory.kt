package kim.jujin.dglc.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.text.input.TextFieldValue
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kotlinx.serialization.json.*

internal enum class VibeScreen { Home, Projects, Chat, Tasks, Files, Code, Changes, Diff, Logs, Terminal, Settings, Models, Approval }

internal class VibeBuffer(base: VibeDocument) {
    var base by mutableStateOf(base)
    val vertical = ScrollState(0)
    val horizontal = ScrollState(0)
    var lastCursor: androidx.compose.ui.text.TextRange? = null
    val editor = TextFileEditor(base.file, base.text)
    var editing by mutableStateOf(false)
    var latest by mutableStateOf<VibeDocument?>(null)
    var saving: String? = null
    var compare by mutableStateOf(false)
}

internal fun command(op: String, vararg params: Pair<String, Any?>) = buildJsonObject {
    put("op", op)
    for ((key, value) in params) when (value) {
        is Boolean -> put(key, value)
        is Number -> put(key, value)
        is JsonElement -> put(key, value)
        is String -> put(key, value)
    }
}

internal fun JsonElement?.getField(key: String) = (this as? JsonObject)?.get(key)
internal fun JsonElement?.str(key: String) = (getField(key) as? JsonPrimitive)?.contentOrNull.orEmpty()
internal fun JsonElement?.profile() = listOf("agent","model","effort").map(::str).filter(String::isNotEmpty).joinToString(" · ")
internal data class VibePrompt(val label: String, val hint: String, val context: String, val confirm: (String) -> Unit)
internal data class VibePlace(
    val screen: VibeScreen,
    val host: String,
    val project: String,
    val conversation: String,
    val file: String?,
)
internal data class PendingDraft(val id: String, val key: String, val value: String)

// One owner per AppModel. Neither the Android saved-state registry nor LocalState owns these buffers.
internal class VibeMemory {
    var screen by mutableStateOf(VibeScreen.Home)
    private val history = mutableListOf<VibePlace>()
    val hosts = mutableStateMapOf<String, VibeHostOverview>()
    val clients = mutableStateMapOf<String, ClientConnection>()
    var host by mutableStateOf("")
    var pending by mutableStateOf<JsonObject?>(null)
    var warning by mutableStateOf("")
    val overview get() = hosts[host] ?: VibeHostOverview()
    val project get() = overview.projects.find { it.id == overview.project }
    val chat get() = overview.conversations.find { it.id == overview.conversation }
    val scope get() = "$host:${overview.project}"
    val key get() = "$scope:${overview.conversation}"
    val drafts = mutableStateMapOf<String, TextFieldValue>()
    val pendingDrafts = mutableMapOf<String, PendingDraft>()
    val documents = mutableStateMapOf<Pair<String,String>, VibeBuffer>()
    val active = mutableStateMapOf<String,String>()
    val trees = mutableStateMapOf<String,VibeDetail>()
    val changes = mutableStateMapOf<String,VibeDetail>()
    val diffs = mutableStateMapOf<String,VibeDetail>()
    val comments = mutableStateMapOf<String,List<VibeReviewComment>>()
    val lists = mutableMapOf<String,LazyListState>()
    val terminals = mutableStateMapOf<String, List<ClientConnection>>()
    var terminal by mutableStateOf<ClientConnection?>(null)
    fun currentTerminal(tabs: List<ClientConnection>): ClientConnection? {
        val attached = terminals[scope].orEmpty().filter { it in tabs }
        return terminal?.takeIf { it in attached } ?: attached.lastOrNull()
    }
    var projectSheet by mutableStateOf(false)
    var logPanel by mutableStateOf(true)
    var prompt by mutableStateOf<VibePrompt?>(null)
    var response by mutableStateOf(TextFieldValue())
    var query by mutableStateOf("")
    var search by mutableStateOf(false)
    var picker by mutableStateOf("")
    var task by mutableStateOf("")
    var split by mutableStateOf(false)
    var refresh by mutableIntStateOf(0)
    var log by mutableIntStateOf(0)
    val current get() = documents[scope to active[scope]]
    val dirty get() = documents.values.any { it.editor.dirty }
    fun go(to: VibeScreen, switching: Boolean = false) {
        projectSheet = false
        if (to == VibeScreen.Home) {
            history.clear()
            pending = null
            warning = ""
        } else if (screen != to || switching) {
            history.add(VibePlace(screen, host, overview.project, overview.conversation, active[scope]))
        }
        screen = to
    }
    fun back() {
        val place = history.removeLastOrNull()
        pending = null
        warning = ""
        if (place == null || place.screen == VibeScreen.Home) {
            go(VibeScreen.Home)
            return
        }
        host = place.host
        if (place.project.isNotEmpty()) {
            place.file?.let { active["$host:${place.project}"] = it }
            if (overview.project != place.project || overview.conversation != place.conversation) {
                pending = command("snapshot", "project" to place.project, "conversation" to place.conversation)
            }
        }
        screen = place.screen
    }
    fun ask(label: String, hint: String = "", context: String = "", confirm: (String) -> Unit) {
        response = TextFieldValue()
        prompt = VibePrompt(label, hint, context, confirm)
    }
    fun submit(q: JsonObject, expected: Long = overview.version): String? {
        if (!overview.connected || overview.busy || pending!=null) { warning=t("vibe.stale");return null }
        val client = clients[host]
        val id = runCatching { client?.vibeRequest(expected, q.toString()) }.getOrNull()
        warning = if (id == null) t("vibe.stale") else ""
        if (id != null) {
            // Lock controls before the next frame can deliver another click.
            hosts[host] = overview.copy(busy = true)
            refresh++
        }
        return id
    }
    fun confirm(label: String, q: JsonObject, context: String = "", hint: String = "") {
        val version = overview.version
        val selected = host
        ask(t(label), hint, context) { value ->
            if (host == selected) submit(buildJsonObject {
                q.forEach { (k,v) -> put(k,v) }; put("confirmed", true)
                if (hint.isNotEmpty()) put("text", value)
            }, version)
        }
    }
    fun send() {
        val draft = drafts[key] ?: return
        if (draft.composition != null || draft.text.isBlank()) return
        val id = submit(command("send","text" to draft.text)) ?: return
        pendingDrafts[host] = PendingDraft(id,key,draft.text)
    }
    fun attach(value: String): Boolean {
        val old = drafts[key] ?: TextFieldValue()
        if (old.composition != null) return false
        val text = old.text + value
        drafts[key] = TextFieldValue(text, androidx.compose.ui.text.TextRange(text.length))
        go(VibeScreen.Chat)
        return true
    }
    fun save(buffer: VibeBuffer) {
        if (!buffer.editing || buffer.latest != null || buffer.editor.value.composition != null) return
        val text = buffer.editor.beginSave() ?: return
        val doc = buffer.base
        buffer.saving = submit(command("save","name" to doc.file,"revision" to doc.revision,"text" to text,
            "newline" to doc.newline,"bom" to doc.bom))
        if (buffer.saving == null) buffer.editor.finishSave(t("vibe.stale"))
    }
    fun openFile(name: String) {
        if (documents.containsKey(scope to name)) { active[scope] = name; go(VibeScreen.Code) }
        submit(command("file", "name" to name))
    }
    fun accept(id: String, state: VibeHostOverview) {
        val previous = hosts.put(id, state)
        val projectKey = "$id:${state.project}"
        val chatKey = "$projectKey:${state.conversation}"
        if (!state.busy) {
            pendingDrafts.remove(id)?.let { sent ->
                val draft = drafts[sent.key]
                if (sent.id == state.ack && draft?.text == sent.value && draft.composition == null) drafts.remove(sent.key)
            }
            documents.filterKeys { it.first.startsWith("$id:") }.values.forEach { b ->
                if (b.saving != null && b.saving != state.ack) {
                    b.editor.finishSave(state.error.ifEmpty { t("vibe.uncertain") })
                    b.saving = null
                }
            }
        }
        val detail = state.detail ?: return
        if (state.busy || (detail == previous?.detail && previous.ack == state.ack && previous.project == state.project)) return
        if (detail.folder.isNotEmpty()) trees[projectKey] = detail
        if (detail.git || detail.modules.isNotEmpty()) {
            changes[chatKey] = detail
            if (detail.file.isEmpty()) {
                diffs.remove(chatKey)
                if (host == id && screen == VibeScreen.Diff) go(VibeScreen.Changes)
            }
        }
        if (detail.file.isNotEmpty()) diffs[chatKey] = detail
        val doc = detail.document ?: return
        val k = projectKey to doc.file
        val old = documents[k]
        when {
            old != null && old.saving == state.ack && old.editor.value.text == doc.text -> {
                old.editor.finishSave(null)
                old.base = doc
                old.saving = null
                old.latest = null
                old.compare = false
                old.editing = false
                // A slow acknowledgement must not reopen this tab over another document.
                return
            }
            old?.saving == state.ack -> documents[k] = VibeBuffer(doc)
            old?.base?.revision == doc.revision -> return
            old != null && (old.editing || old.editor.dirty) -> { old.latest = doc; return }
            else -> documents[k] = VibeBuffer(doc)
        }
        active[projectKey] = doc.file
        if (id == host && screen == VibeScreen.Files) go(VibeScreen.Code)
    }
}
