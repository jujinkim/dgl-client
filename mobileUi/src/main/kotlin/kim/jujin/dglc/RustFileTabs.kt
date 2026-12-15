package kim.jujin.dglc

import android.content.Context
import kim.jujin.dglc.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*
import uniffi.dgl_core.CoreException
import uniffi.dgl_core.NativeFileTransfer
import uniffi.dgl_core.NativeFiles
import uniffi.dgl_core.NativeTextDocument
import java.security.MessageDigest

internal fun HostProfile.trustReference() = "trust-" + MessageDigest.getInstance("SHA-256")
    .digest(endpoint.toByteArray()).joinToString("") { "%02x".format(it) }

internal class TrustRecordMismatch : Exception(t("connection.trust_record_mismatch"))

internal fun HostProfile.verifiedFingerprint(credentials: CredentialStore, local: LocalState): String? =
    local.trust[endpoint]?.also {
        if (credentials.read(trustReference())?.password != it) throw TrustRecordMismatch()
    }

class RustFileTabs(context: Context, private val model: AppModel) : FileTabs {
    private val documents = AndroidDocuments(context.applicationContext.contentResolver)
    private val json = Json { encodeDefaults = true; ignoreUnknownKeys = true }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private class Tab(val host: HostProfile, val pane: String?) {
        var native: NativeFiles? = null
        var document: NativeTextDocument? = null
        val opening = Mutex()
        var navigation = 0L
        val jobs = mutableMapOf<Long, NativeFileTransfer>()
        val requests = mutableMapOf<Long, FileCopy>()
    }
    private val owners = mutableMapOf<FileTabKey, Tab>()
    private var nextJob = 0L
    override val tabs = MutableStateFlow<Map<FileTabKey, FileTabState>>(emptyMap())

    private fun change(key: FileTabKey, f: (FileTabState) -> FileTabState) {
        tabs.value[key]?.let { tabs.value += key to f(it) }
    }
    override fun open(host: HostProfile, session: String?, pane: String?, name: String?) {
        val key = FileTabKey(host.id, session)
        if (key !in owners) {
            owners[key] = Tab(host, pane)
            val title = listOfNotNull("SFTP", host.alias, name ?: session).joinToString(" · ")
            tabs.value += key to FileTabState(title, loading = false, endpoint = host.endpoint)
            browse(key, null)
        }
    }
    override fun toggle(key: FileTabKey, name: String) = change(key) { state ->
        if (state.listing.entries.any { it.name == name && it.selectable }) {
            state.copy(selected = if (name in state.selected) state.selected - name else state.selected + name)
        } else state
    }
    private fun native(tab: Tab, key: FileTabKey): NativeFiles {
        val host = tab.host
        val cred = model.credentials.read(host.credentialRef) ?: error(t("host.credentials_hint"))
        val trusted = host.verifiedFingerprint(model.credentials, model.local.value)
        val secret = buildJsonObject {
            put("password", cred.password); put("privateKey", cred.privateKey); put("passphrase", cred.passphrase)
        }
        return NativeFiles(json.encodeToString(HostProfile.serializer(), host), secret.toString(), trusted, key.session, tab.pane)
    }
    override fun previewReference(raw: String): PreviewReference? =
        uniffi.dgl_core.terminalFile(raw)?.let {
            PreviewReference(raw, it.path, it.image, it.line?.coerceAtMost(Int.MAX_VALUE.toUInt())?.toInt())
        }

    override suspend fun preview(key: FileTabKey, reference: PreviewReference, host: HostProfile?,
        pane: String?): PreviewContent {
        val owner = if (host == null) owners[key] ?: error(t("preview.stale")) else null
        val existing = owner?.native
        val data = withContext(Dispatchers.IO) {
            // Never navigate, replace or close an existing file browser on a terminal click.
            if (host != null) {
                check(host.id == key.host && pane != null) { t("preview.stale") }
                native(Tab(host, pane), key).use { it.preview(reference.raw) }
            } else {
                checkNotNull(existing) { t("preview.stale") }.preview(reference.raw)
            }
        }
        if (owner != null) check(owners[key] === owner && owner.native === existing) { t("preview.stale") }
        return PreviewContent(data.path, data.bytes)
    }

    override fun browse(key: FileTabKey, path: String?) {
        val tab = owners[key] ?: return
        val request = ++tab.navigation
        fun current() = owners[key] === tab && tab.navigation == request
        change(key) { it.copy(loading = true, browsePath = path, error = null, fingerprint = null) }
        scope.launch {
            try {
                val client = tab.opening.withLock {
                    if (!current()) return@launch
                    tab.native ?: withContext(Dispatchers.IO) { native(tab, key) }.also {
                        if (owners[key] !== tab) { it.close(); return@launch }
                        tab.native = it
                    }
                }
                if (!current()) return@launch
                val list = withContext(Dispatchers.IO) { json.decodeFromString(FileListing.serializer(), client.list(path)) }
                if (current()) change(key) { it.copy(listing = list, loading = false, browsePath = null,
                    selected = if (list.path == it.listing.path) it.selected.intersect(list.entries.filter(FileEntry::selectable).map(FileEntry::name).toSet()) else emptySet()) }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (current()) change(key) { it.copy(loading = false, error = e.message,
                    fingerprint = if ((e as? CoreException.Failure)?.code == "HostKeyUnknown") tab.native?.fingerprint() else null) }
            }
        }
    }
    override fun trust(key: FileTabKey) {
        val tab = owners[key] ?: return
        val state = tabs.value[key] ?: return
        val fingerprint = state.fingerprint ?: return
        try {
            val host = tab.host
            model.modify { old ->
                val known = old.trust[host.endpoint]
                check(known == null || known == fingerprint) { t("connection.trust_record_mismatch") }
                if (known == null) model.credentials.write(host.trustReference(), Credential(password = fingerprint))
                old.copy(trust = old.trust + (host.endpoint to fingerprint))
            }
            tab.native?.close(); tab.native = null
            browse(key, state.browsePath)
        } catch (e: Exception) { change(key) { it.copy(error = e.message) } }
    }
    override fun delete(key: FileTabKey, names: Set<String>) {
        val tab = owners[key] ?: return
        val state = tabs.value[key] ?: return
        val client = tab.native ?: return
        val path = state.listing.path
        val targets = state.listing.entries.map(FileEntry::name).filter(names::contains)
        if (state.deleting || path.isEmpty() || targets.isEmpty()) return
        change(key) { it.copy(deleting = true, error = null) }
        scope.launch {
            val error = try {
                withContext(Dispatchers.IO) { client.remove(targets.map { path.trimEnd('/') + "/" + it }) }
                null
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { e.message ?: e.toString() }
            if (owners[key] !== tab) return@launch
            change(key) { it.copy(deleting = false, selected = it.selected - targets.toSet()) }
            // Entries removed before a failure stay removed, so the folder is always reloaded.
            browse(key, path)
            if (error != null) change(key) { it.copy(error = error) }
        }
    }
    override fun createFolder(key: FileTabKey, name: String) =
        changeName(key, name) { client, path -> client.createFolder(path, name) }
    override fun rename(key: FileTabKey, from: String, name: String) =
        changeName(key, name) { client, path -> client.rename(path.trimEnd('/') + "/" + from, name) }
    /** Runs one name change in the open folder, then reloads it with [name] selected. */
    private fun changeName(key: FileTabKey, name: String, run: (NativeFiles, String) -> Unit) {
        val tab = owners[key] ?: return
        val state = tabs.value[key] ?: return
        val client = tab.native ?: return
        val path = state.listing.path
        if (!state.editable) return
        change(key) { it.copy(working = true, error = null) }
        scope.launch {
            val error = try {
                withContext(Dispatchers.IO) { run(client, path) }
                null
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { fileError((e as? CoreException.Failure)?.code ?: e.message ?: e.toString()) }
            if (owners[key] !== tab) return@launch
            change(key) { it.copy(working = false, selected = if (error == null) setOf(name) else it.selected) }
            browse(key, path)
            if (error != null) change(key) { it.copy(error = error) }
        }
    }
    override fun editText(key: FileTabKey, name: String) {
        val tab = owners[key] ?: return
        val state = tabs.value[key] ?: return
        val client = tab.native ?: return
        val entry = state.renameTarget?.takeIf { it.regular && !it.directory && it.name == name } ?: return
        if (state.loading || !state.editable || state.editor != null) return
        val size = entry.size
        if (size == null || size !in 0L..TextFileEditor.MAX_BYTES.toLong()) {
            change(key) { it.copy(error = t("editor.unsupported")) }
            return
        }
        val path = state.listing.path.trimEnd('/') + "/" + name
        val navigation = tab.navigation
        change(key) { it.copy(working = true, error = null) }
        scope.launch {
            var opened: NativeTextDocument? = null
            try {
                val text = withContext(Dispatchers.IO) {
                    client.openText(path, size.toULong()).also { opened = it }.text()
                }
                if (owners[key] !== tab || navigation != tab.navigation) return@launch
                tab.document = opened
                opened = null
                change(key) { it.copy(editor = TextFileEditor(path, text)) }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (owners[key] === tab && navigation == tab.navigation)
                    change(key) { it.copy(error = (e as? CoreException.Failure)?.code ?: e.toString()) }
            } finally {
                opened?.close()
                if (owners[key] === tab) change(key) { it.copy(working = false) }
            }
        }
    }

    override fun saveText(key: FileTabKey) {
        val tab = owners[key] ?: return
        val original = tab.document ?: return
        val editor = tabs.value[key]?.editor ?: return
        val text = editor.beginSave() ?: return
        scope.launch {
            var saved: NativeTextDocument? = null
            try {
                withContext(Dispatchers.IO) { saved = original.save(text) }
                if (owners[key] !== tab || tab.document !== original) return@launch
                tab.document = saved
                saved = null
                original.close()
                editor.finishSave(null)
                browse(key, tabs.value.getValue(key).listing.path)
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) {
                if (owners[key] === tab) editor.finishSave((e as? CoreException.Failure)?.code ?: e.toString())
            } finally { saved?.close() }
        }
    }

    override fun closeEditor(key: FileTabKey) {
        val tab = owners[key] ?: return
        if (tabs.value[key]?.editor?.saving == true) return
        tab.document?.close()
        tab.document = null
        change(key) { it.copy(editor = null) }
    }

    override fun copy(key: FileTabKey, request: FileCopy) {
        val tab = owners[key] ?: return
        val job = tab.native?.transfer(documents, request.upload, request.sources, request.destination) ?: return
        val id = ++nextJob
        tab.jobs[id] = job
        tab.requests[id] = request
        scope.launch {
            try {
                val location = if (request.upload) request.destination
                    else withContext(Dispatchers.IO) { documents.describe(request.destination) }
                change(key) { it.copy(targets = it.targets + (id to FileTarget(request.upload, location)), transfersOpen = true) }
                while (owners[key] === tab) {
                    val p = json.decodeFromString(FileProgress.serializer(), job.progress())
                    change(key) {
                        // A new overwrite prompt waits for an answer, so it must be visible.
                        val asks = p.conflict != null && p.conflict != it.transfers[id]?.conflict
                        it.copy(transfers = it.transfers + (id to p), transfersOpen = it.transfersOpen || asks)
                    }
                    if (p.done) {
                        if (p.error == null) {
                            tab.requests.remove(id)
                            val state = tabs.value[key]
                            if (request.upload && state?.loading == false && state.listing.path == request.destination) browse(key, request.destination)
                        }
                        break
                    }
                    delay(150)
                }
            } finally {
                tab.jobs.remove(id)?.close()
            }
        }
    }
    override fun showTransfers(key: FileTabKey, open: Boolean) = change(key) { it.copy(transfersOpen = open) }
    override fun clearFinished(key: FileTabKey) = change(key) { state ->
        val finished = state.transfers.filterValues(FileProgress::succeeded).keys
        state.copy(transfers = state.transfers - finished, targets = state.targets - finished)
    }
    override fun cancel(key: FileTabKey, job: Long) { owners[key]?.jobs?.get(job)?.cancel() }
    override fun overwrite(key: FileTabKey, job: Long, expected: String) { owners[key]?.jobs?.get(job)?.overwrite(expected) }
    override fun retry(key: FileTabKey, job: Long) { owners[key]?.requests?.get(job)?.let { copy(key, it) } }
    override fun close(key: FileTabKey) {
        val tab = owners.remove(key) ?: return
        tab.jobs.values.forEach { it.cancel(); it.close() }; tab.jobs.clear()
        tab.document?.close()
        tab.native?.close()
        tabs.value -= key
    }
    override fun shutdown() { owners.keys.toList().forEach(::close); scope.cancel() }
}
