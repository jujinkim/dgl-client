package kim.jujin.dglc

import kim.jujin.dglc.core.HostProfile
import kim.jujin.dglc.core.tr
import kotlinx.coroutines.flow.StateFlow
import kotlinx.serialization.Serializable
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

data class FileTabKey(val host: String, val session: String?)
@Serializable data class FileEntry(val name: String, val directory: Boolean, val regular: Boolean, val size: Long? = null,
    /** Last modification as Unix seconds, when the server or provider reports it. */
    val modified: Long? = null) {
    /** Regular files can be transferred and deleted; folders can only be deleted for now. */
    val selectable get() = directory || regular
    /** Folders are marked before their name so they stand apart from files. */
    val label get() = if (directory) "📁 $name" else name
    /** Folder sizes from servers are block counts, so only files show a size. */
    val sizeLabel get() = when {
        directory -> "—"
        size == null -> ""
        else -> byteSize(size)
    }
    fun modifiedLabel(zone: ZoneId = ZoneId.systemDefault()): String =
        modified?.let { MODIFIED.format(Instant.ofEpochSecond(it).atZone(zone)) } ?: ""
}
private val MODIFIED = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm", Locale.ROOT)
/** Binary units with one decimal below ten; matches the desktop grid. */
fun byteSize(bytes: Long): String {
    val units = listOf("B", "KB", "MB", "GB", "TB")
    var value = bytes.toDouble()
    var unit = 0
    while (value >= 1024 && unit < units.lastIndex) { value /= 1024; unit++ }
    return when {
        unit == 0 -> "$bytes B"
        value < 10 -> String.format(Locale.ROOT, "%.1f %s", value, units[unit])
        else -> String.format(Locale.ROOT, "%.0f %s", value, units[unit])
    }
}
@Serializable data class FileListing(val path: String = "", val entries: List<FileEntry> = emptyList(), val fallback: String? = null)
@Serializable data class FileProgress(val item: String = "", val bytes: Long = 0, val size: Long? = null, val completed: Long = 0,
    /** Final names of the items written so far, in transfer order. */
    val copied: List<String> = emptyList(),
    /** Every item of the request in transfer order; items before [completed] are finished. */
    val files: List<FileItemProgress> = emptyList(),
    val conflict: String? = null,
    /** Waiting in the connection's queue for a free transfer slot. */
    val queued: Boolean = false,
    val done: Boolean = false, val error: String? = null) {
    /** Whole percent of the request, or null when a source size is unknown. */
    fun percent(): Int? = if (done && error == null) 100 else percentOf(bytes, size)
    fun finished(index: Int) = index < completed
    /** Completed without an error; failed and cancelled transfers stay for a retry. */
    val succeeded get() = done && error == null
}
@Serializable data class FileItemProgress(val name: String = "", val size: Long? = null, val bytes: Long = 0) {
    /** Whole percent of the item, or null when its size is unknown. */
    fun percent(finished: Boolean): Int? = if (finished) 100 else percentOf(bytes, size)
}
/** Whole percent capped at 99 until the caller knows the work finished; matches the Rust core. */
fun percentOf(bytes: Long, size: Long?): Int? = when {
    size == null -> null
    size <= 0L -> 0
    else -> (bytes.coerceIn(0, size).toDouble() / size * 100).toInt().coerceAtMost(99)
}
/** Transfers still running or waiting; closing the browser would end them. */
fun FileTabState?.activeTransfers(): Int = this?.transfers?.values?.count { !it.done } ?: 0
/** The tab strip label of a connection tab: SFTP while its browser is shown, else its transfers in flight. */
fun FileTabState?.tabBadge(shown: Boolean): String? = when {
    this == null -> null
    shown -> "SFTP"
    else -> activeTransfers().takeIf { it > 0 }?.let { tr("files.tab_transfers", it) }
}
/** One-based place of a waiting transfer; ids grow in the order transfers were queued. */
fun Map<Long, FileProgress>.queuePosition(id: Long): Int = count { (other, p) -> other <= id && p.queued }
data class FileTabState(val title: String, val listing: FileListing = FileListing(), val loading: Boolean = true,
    val browsePath: String? = null, val error: String? = null, val fingerprint: String? = null,
    val selected: Set<String> = emptySet(), val transfers: Map<Long, FileProgress> = emptyMap(),
    val deleting: Boolean = false, val targets: Map<Long, FileTarget> = emptyMap(),
    /** `host:port` of the server, shown when its host key needs to be verified. */
    val endpoint: String = "",
    /** Whether the transfer list is expanded; new transfers and new overwrite prompts expand it. */
    val transfersOpen: Boolean = false,
    /** A folder is being created or an entry renamed. */
    val working: Boolean = false,
    val editor: TextFileEditor? = null) {
    /** The single selected entry of the open folder, the only selection that can be renamed. */
    val renameTarget: FileEntry? get() = selected.singleOrNull()?.let { name -> listing.entries.firstOrNull { it.name == name } }
    /** Whether the open folder can take a new folder or a rename now. */
    val editable get() = listing.path.isNotEmpty() && !deleting && !working
}
/** Readable text for a failed file operation; a name clash names the existing path. */
fun fileError(code: String): String =
    if (code.startsWith(EXISTS)) tr("files.exists", code.removePrefix(EXISTS)) else code
private const val EXISTS = "Already exists: "
/** Where a transfer writes: a remote folder for uploads, a readable local folder name for downloads. */
data class FileTarget(val upload: Boolean, val location: String)
data class FileCopy(val upload: Boolean, val sources: List<String>, val destination: String)

data class PreviewReference(val raw: String, val path: String, val image: Boolean, val line: Int?)
data class PreviewContent(val path: String, val bytes: ByteArray)

interface FileTabs {
    fun previewReference(raw: String): PreviewReference? = null
    /** An explicit read. A terminal supplies its own connection and selected pane,
     * independent of any open SFTP tab or transfer. */
    suspend fun preview(key: FileTabKey, reference: PreviewReference, host: HostProfile? = null,
        pane: String? = null): PreviewContent = error("Preview unavailable")

    val tabs: StateFlow<Map<FileTabKey, FileTabState>>
    /** Opens the browser of a connection tab, or keeps the one already open for [session]. */
    fun open(host: HostProfile, session: String?, pane: String?, name: String?)
    fun close(key: FileTabKey)
    fun browse(key: FileTabKey, path: String?)
    fun trust(key: FileTabKey)
    fun toggle(key: FileTabKey, name: String)
    /** Removes the named entries of the current folder; folders are removed with their contents. */
    fun delete(key: FileTabKey, names: Set<String>)
    /** Creates [name] in the open folder, then reloads it with the new folder selected. */
    fun createFolder(key: FileTabKey, name: String)
    /** Renames [from] in the open folder without replacing an existing [name], then selects it. */
    fun rename(key: FileTabKey, from: String, name: String)
    fun editText(key: FileTabKey, name: String)
    fun saveText(key: FileTabKey)
    fun closeEditor(key: FileTabKey)
    fun copy(key: FileTabKey, request: FileCopy)
    fun showTransfers(key: FileTabKey, open: Boolean)
    /** Removes completed transfers from the list. */
    fun clearFinished(key: FileTabKey)
    fun cancel(key: FileTabKey, job: Long)
    fun overwrite(key: FileTabKey, job: Long, expected: String)
    fun retry(key: FileTabKey, job: Long)
    fun shutdown()
}
