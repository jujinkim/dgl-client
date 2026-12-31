package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kim.jujin.dglc.ClientConnection
import kim.jujin.dglc.core.*
import kotlinx.serialization.json.JsonObject

internal const val DefaultArchiveDays = 7
internal val ArchiveDays = 1..15

/** One listed project on its own host. What it reads or saves never goes to the open chat instead. */
internal sealed class ProjectSheet(val host: String, val project: String, val name: String) {
    abstract fun disconnected()
    fun available(state: VibeHostOverview?) = state?.connected == true && state.installed &&
        state.projects.any { it.id == project }
}

internal class ArchiveSheet(host: String, project: String, name: String) : ProjectSheet(host, project, name) {
    /** Receipts can repeat on a replacement connection. Keep each displayed row tied to its read. */
    class Read(val client: ClientConnection, val generation: Long, val version: Long, val receipt: String?)
    var read by mutableStateOf<Read?>(null)
    val receipt get() = read?.receipt
    val asked get() = read?.version

    fun page(view: VibeMemory): VibeArchivedChats? {
        val request = read ?: return null
        val state = view.hosts[host] ?: return null
        if (view.source(host) !== request.client || request.client.generation != request.generation || !available(state)) return null
        return state.archivedChats?.takeIf { it.id == request.receipt && it.project == project }
    }
    override fun disconnected() = reload()
    fun reload() { read = null }
}

internal sealed class ProjectEditSheet(host: String, project: String, name: String, val title: String) :
    ProjectSheet(host, project, name) {
    /** The project as it was shown. Another device may change it before this one saves. */
    var base by mutableStateOf<VibeProject?>(null)
    abstract val valid: Boolean
    abstract fun matches(current: VibeProject): Boolean
    abstract fun request(): JsonObject
    var saving by mutableStateOf(false)
        private set
    /** Until the core has accepted the change it can still be cancelled. */
    var receipt by mutableStateOf<String?>(null)
    var error by mutableStateOf("")
        private set

    fun start() { saving = true; receipt = null; error = "" }
    fun fail(message: String) { saving = false; receipt = null; error = message }
    fun stale(current: VibeProject) {
        // Keep the user's choice and show the new baseline for an explicit retry.
        base = current
        fail(t("vibe.stale"))
    }
    override fun disconnected() {
        if (saving) fail(t(if (receipt == null) "vibe.offline" else "vibe.uncertain"))
    }
}

internal class AutoArchiveSheet(host: String, project: String, name: String) :
    ProjectEditSheet(host, project, name, "vibe.auto_archive") {
    var choice by mutableStateOf<Int?>(null)
    val days get() = choice ?: base?.autoArchiveDays ?: 0
    override val valid get() = days in 0..ArchiveDays.last
    override fun matches(current: VibeProject) = current.autoArchiveDays == days
    override fun request() = command("autoArchive", "days" to days)

    fun turn(on: Boolean) {
        choice = if (on) base?.autoArchiveDays?.takeIf { it > 0 } ?: DefaultArchiveDays else 0
    }
}

internal class RenameProjectSheet(host: String, project: String, name: String) :
    ProjectEditSheet(host, project, name, "vibe.rename") {
    // A recent project may have a different name by the time its host connects.
    private var edited by mutableStateOf<TextFieldValue?>(null)
    var input: TextFieldValue
        get() = edited ?: (base?.name ?: name).let { TextFieldValue(it, TextRange(0, it.length)) }
        set(value) { if (!saving) edited = value }
    private val value get() = input.text.trim()
    override val valid get() = value.let { it.codePointCount(0, it.length) in 1..120 && it.none(Char::isISOControl) }
    override fun matches(current: VibeProject) = current.name == value
    override fun request() = command("renameProject", "text" to value)
}

internal fun VibeMemory.showProjectSheet(page: ProjectSheet) {
    if (page is ProjectEditSheet) page.base = hosts[page.host]?.projects?.find { it.id == page.project }
    sheet = page
    refresh++
}

private fun VibeMemory.isOpen(page: ProjectSheet) =
    !onHome && !loadingPage && host == page.host && overview.project == page.project

/** The poll calls this right after it has read the host, so the request carries a current version. */
internal fun VibeMemory.advanceProjectSheet() {
    when (val page = sheet) {
        is ArchiveSheet -> readArchive(page)
        is ProjectEditSheet -> advanceProjectEdit(page)
        null -> Unit
    }
}

private fun VibeMemory.readArchive(page: ArchiveSheet) {
    val state = hosts[page.host] ?: return
    val client = source(page.host) ?: return
    if (!page.available(state) || state.busy || page.host == host && pending != null) return
    // The core drops the list when the subscription changes or a chat is restored. Then it is read again.
    if (page.page(this) != null || page.asked == state.version) return
    val generation = client.generation
    val receipt = runCatching { client.vibeRequest(state.version,
        command("archivedChats", "project" to page.project).toString()) }.getOrNull()?.takeIf(String::isNotBlank)
    // Retry only after a newer version or an explicit refresh.
    page.read = ArchiveSheet.Read(client, generation, state.version, receipt)
}

internal fun VibeMemory.openArchived(page: ArchiveSheet, chat: VibeConversation, read: ArchiveSheet.Read? = page.read) {
    val list = page.page(this) ?: return
    if (page !== sheet || read !== page.read || list.loading || list.failed ||
        chat.id.isBlank() || chat.archived != 1 || chat !in list.conversations) return
    sheet = null
    openProject(page.host, page.project, chat.id)
}

/** Only the open project accepts settings, so another one is opened first. Cancelling changes nothing. */
internal fun VibeMemory.saveProjectEdit(page: ProjectEditSheet) {
    val base = page.base ?: return
    val state = hosts[page.host] ?: return
    if (page !== sheet || page.saving || !page.valid || !page.available(state)) return
    if (page.matches(base)) { sheet = null; return }
    if (source(page.host) == null) return page.fail(t("vibe.offline"))
    // Reject a change already visible in the picker before switching away from the current chat.
    val current = state.projects.first { it.id == page.project }
    if (current.revision != base.revision) return page.stale(current)
    page.start()
    if (!isOpen(page)) openProject(page.host, page.project)
}

private fun VibeMemory.advanceProjectEdit(page: ProjectEditSheet) {
    val state = hosts[page.host] ?: return
    val current = state.projects.find { it.id == page.project }
    if (page.base == null && state.connected) page.base = current
    if (!page.saving || state.busy) return
    val receipt = page.receipt
    when {
        receipt != null -> if (page.available(state) && state.error.isEmpty() && state.ack == receipt &&
            state.project == page.project && current != null && page.matches(current)) sheet = null else {
            page.base = current
            page.fail(state.error.ifEmpty { t("vibe.uncertain") })
        }
        !page.available(state) -> page.fail(t("vibe.stale"))
        host == page.host && loadingPage && !selectionRejected -> Unit
        !isOpen(page) || current == null -> page.fail(state.error.ifEmpty { t("vibe.stale") })
        current.revision != page.base?.revision -> page.stale(current)
        else -> page.receipt = submit(page.request()) { page.fail(t("vibe.stale")) }
    }
}

@Composable internal fun VibeMemory.ProjectSheetDialog(page: ProjectSheet, height: Dp) {
    val edit = page as? ProjectEditSheet
    val dismiss = { if (edit?.receipt == null) sheet = null }
    val state = hosts[page.host]
    val alias = clients[page.host]?.host?.alias ?: page.host
    Dialog(dismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.padding(horizontal = 12.dp).widthIn(max = 516.dp).fillMaxWidth().heightIn(max = height * 0.8f)) {
            Column {
                Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget).padding(start = VibeInset),
                    verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).semantics { heading() }) {
                        Text(t(edit?.title ?: "vibe.archived_chats"),
                            fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        VLabel("${edit?.base?.name ?: page.name} · $alias")
                    }
                    if (page is ArchiveSheet) VIcon(UiIcons.refresh, t("vibe.refresh")) { page.reload(); refresh++ }
                    VIcon(UiIcons.close, t("common.close"), enabled = edit?.receipt == null, click = dismiss)
                }
                HorizontalDivider()
                when (page) {
                    is ArchiveSheet -> ArchivedChats(page, state)
                    is ProjectEditSheet -> ProjectEdit(page, state)
                }
            }
        }
    }
}

@Composable private fun VibeMemory.offlineNote(host: String): String =
    clients[host]?.status?.collectAsState()?.value?.message?.ifBlank { null } ?: t("vibe.offline")

@Composable private fun VibeMemory.ArchivedChats(page: ArchiveSheet, state: VibeHostOverview?) {
    val read = page.read
    val list = page.page(this)
    val chats = remember(list) {
        list?.conversations.orEmpty().filter { it.archived == 1 && it.id.isNotBlank() }.distinctBy { it.id }
    }
    val note = when {
        state?.connected != true -> offlineNote(page.host)
        !page.available(state) -> t("vibe.stale")
        list?.failed == true || page.asked == state.version && page.receipt == null -> t("vibe.error")
        list == null || list.loading -> t("preview.loading")
        chats.isEmpty() -> t("vibe.archived_empty")
        else -> null
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val stacked = stacksCompletedAt(maxWidth, LocalDensity.current.fontScale)
        LazyColumn(Modifier.fillMaxWidth()) {
            if (note != null) item {
                Text(note, Modifier.padding(VibeInset, 16.dp).semantics { liveRegion = LiveRegionMode.Polite }, fontSize = 14.sp)
            } else items(chats, key = { it.id }) { chat ->
                val key = draftScope(page.host, page.project) + chat.id
                ChatRow(chat, key == this@ArchivedChats.key && !onHome, hasDraft(key), true, stacked) {
                    openArchived(page, chat, read)
                }
            }
        }
    }
}

@Composable private fun AutoArchive(page: AutoArchiveSheet, ready: Boolean) {
    SettingsToggleRow(t("vibe.auto_archive"), page.days > 0, t("vibe.auto_archive_note"), ready) { page.turn(it) }
    if (page.days > 0) Row(Modifier.fillMaxWidth().padding(horizontal = VibeInset), verticalAlignment = Alignment.CenterVertically) {
        val less = t("settings.decrease")
        val more = t("settings.increase")
        VAction("−", modifier = Modifier.semantics { contentDescription = less },
            enabled = ready && page.days > ArchiveDays.first) { page.choice = page.days - 1 }
        Text(tr("vibe.auto_archive_days", page.days), Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
            textAlign = TextAlign.Center, fontSize = 14.sp)
        VAction("＋", modifier = Modifier.semantics { contentDescription = more },
            enabled = ready && page.days < ArchiveDays.last) { page.choice = page.days + 1 }
    }
}

@Composable private fun VibeMemory.ProjectEdit(page: ProjectEditSheet, state: VibeHostOverview?) {
    val colors = MaterialTheme.colorScheme
    val ready = page.available(state) && page.base != null && !page.saving
    Column(Modifier.verticalScroll(rememberScrollState()).padding(vertical = 4.dp)) {
        when (page) {
            is AutoArchiveSheet -> AutoArchive(page, ready)
            is RenameProjectSheet -> OutlinedTextField(page.input, { page.input = it },
                Modifier.fillMaxWidth().padding(horizontal = VibeInset), singleLine = true, enabled = ready,
                label = { Text(t("vibe.name")) }, isError = !page.valid,
                supportingText = { if (!page.valid) Text(t("vibe.project_name_invalid")) })
        }
        val note = when {
            page.error.isNotEmpty() -> page.error
            state?.connected != true -> offlineNote(page.host)
            !page.available(state) -> t("vibe.stale")
            page.saving || page.base == null -> t("preview.loading")
            !isOpen(page) -> t("vibe.auto_archive_open")
            else -> null
        }
        if (note != null) Text(note, Modifier.padding(VibeInset, 6.dp).semantics { liveRegion = LiveRegionMode.Polite },
            fontSize = 13.sp, lineHeight = 18.sp,
            color = if (page.error.isNotEmpty()) colors.error else colors.onSurfaceVariant)
        FlowRow(Modifier.fillMaxWidth().padding(horizontal = VibeInset),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
            VAction(t("common.cancel"), enabled = page.receipt == null) { sheet = null }
            VAction(t("common.save"), style = VActionStyle.Primary, enabled = ready && page.valid) { saveProjectEdit(page) }
        }
    }
}
