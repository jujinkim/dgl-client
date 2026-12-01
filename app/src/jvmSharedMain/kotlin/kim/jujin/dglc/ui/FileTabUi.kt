package kim.jujin.dglc.ui

import androidx.compose.material3.*
import androidx.compose.runtime.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*

/** The browser key while [client]'s tab shows SFTP instead of its terminal. */
@Composable internal fun shownFiles(model: AppModel, client: ClientConnection): FileTabKey? {
    val session by client.session.collectAsState()
    val shown by model.filesShown.collectAsState()
    val tabs = model.fileTabs?.tabs?.collectAsState()?.value.orEmpty()
    return FileTabKey(client.host.id, session).takeIf { it in shown && it in tabs }
}

@Composable internal fun filesTabBadge(model: AppModel, client: ClientConnection): String? {
    val session by client.session.collectAsState()
    val shown by model.filesShown.collectAsState()
    val tabs = model.fileTabs?.tabs?.collectAsState()?.value.orEmpty()
    val key = FileTabKey(client.host.id, session)
    return tabs[key].tabBadge(key in shown)
}

/**
 * Runs a close at once, or after a confirmation while the browser still has transfers
 * running or waiting, since closing ends them with the SFTP connection.
 */
@Composable internal fun rememberFilesCloser(model: AppModel): (FileTabKey, () -> Unit) -> Unit {
    var pending by remember { mutableStateOf<Pair<Int, () -> Unit>?>(null) }
    pending?.let { (count, action) ->
        AlertDialog(onDismissRequest = { pending = null }, title = { Text(t("files.close_running_title")) },
            text = { Text(tr("files.close_running_message", count)) },
            confirmButton = { TextButton({ pending = null; action() }) { Text(t("common.close"), color = MaterialTheme.colorScheme.error) } },
            dismissButton = { TextButton({ pending = null }) { Text(t("common.cancel")) } })
    }
    return remember(model) { { key, action -> model.activeTransfers(key).let { if (it > 0) pending = it to action else action() } } }
}

/** A connection tab's SFTP browser; [back] handles the system back gesture on a phone. */
@Composable internal fun TabFilePanel(model: AppModel, browser: FileTabKey, back: Boolean) {
    val files = model.fileTabs ?: return
    val state = files.tabs.collectAsState().value[browser] ?: return
    val closer = rememberFilesCloser(model)
    key(browser) {
        PlatformFilePanel(files, browser, state, { model.showTerminal(browser) }, { closer(browser) { model.closeFiles(browser) } }, back)
    }
}
