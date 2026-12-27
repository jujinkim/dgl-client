package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.sp
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import java.util.UUID
import kotlinx.coroutines.flow.first

/** A tab's SFTP browser; [terminal] shows the tab's terminal again and [back] lets the system back gesture do it. */
@Composable internal expect fun PlatformFilePanel(files: FileTabs, key: FileTabKey, state: FileTabState,
    terminal: () -> Unit, close: () -> Unit, back: Boolean)
@Composable expect fun PlatformTerminal(client: ClientConnection, preferences: Preferences, modifier: Modifier)
@Composable expect fun ImportKeyButton(onKey: (String) -> Unit, onError: (String) -> Unit)
@Composable expect fun PlatformInputRegistration(client: ClientConnection, preferences: Preferences, allowed: () -> Boolean)
@Composable expect fun PlatformConnectionSettings(model: AppModel)
@Composable expect fun PlatformInputSettings(preferences: Preferences, update: (Preferences) -> Unit)
/** Installed monospace family picker for the terminal; empty selects the platform default. */
@Composable expect fun PlatformTerminalFontSettings(family: String, select: (String) -> Unit)
/** Clipboard writer scoped to the calling composition, not to a process-wide context. */
@Composable expect fun rememberPublicKeyCopier(): (String) -> Unit
internal val LocalAppModel = staticCompositionLocalOf<AppModel?> { null }
// Height removed by IME only; system bars/cutouts already belong to the logical viewport.
internal val LocalTerminalOcclusion = staticCompositionLocalOf<WindowInsets> { WindowInsets(0) }

@Composable internal fun MobileAppIcon() {
    Image(AppIcon, contentDescription = "DaGaLi", modifier = Modifier.size(24.dp)
        .clip(androidx.compose.foundation.shape.RoundedCornerShape(4.dp)))
}

@Composable fun App(model: AppModel) {
    val local by model.local.collectAsState()
    val connections by model.connections.collectAsState()
    val selected by model.selected.collectAsState()
    val files = model.fileTabs
    // The selected tab may show its SFTP browser in place of the terminal.
    val selectedFiles = selected?.let { client -> key(client) { shownFiles(model, client) } }
    val expandedHosts by model.expandedHosts.collectAsState()
    val hostProbes by model.hostProbes.collectAsState()
    val inputBlocks by model.inputBlocks.collectAsState()
    val appInputOwner = remember { Any() }
    LaunchedEffect(connections, selected) { model.reconcileWorkspace() }
    SideEffect { model.workspaceEnabled = true }
    val dark = when (local.preferences.theme) { "dark" -> true; "light" -> false; else -> isSystemInDarkTheme() }
    var edit by remember { mutableStateOf<HostProfile?>(null) }
    var adding by remember { mutableStateOf(false) }
    var settings by remember { mutableStateOf<SettingsLaunch?>(null) }
    var agentDetails by remember { mutableStateOf<Pair<ClientConnection, String?>?>(null) }
    var notifications by remember { mutableStateOf<NotificationList?>(null) }
    var agentStatus by remember { mutableStateOf<ClientConnection?>(null) }
    LaunchedEffect(selected, connections) {
        if (agentStatus?.let { it !== selected || it !in connections } == true) agentStatus = null
    }
    val mobileTabState = rememberLazyListState()
    val captureFocus = rememberAppFocusCapture()
    var restoreNotificationFocus by remember { mutableStateOf<() -> Unit>({}) }
    var availableBounds by remember { mutableStateOf(Rect.Zero) }
    var tmuxNavigationClient by remember { mutableStateOf<ClientConnection?>(null) }
    val agentNav by model.agentNavigation.collectAsState()
    val agentError by model.agentNavigationError.collectAsState()
    val agentNotices by model.agentNotifications.collectAsState()
    val issues by model.generalNotifications.recent.collectAsState()
    val readThrough by model.generalNotifications.readThrough.collectAsState()
    fun unread(list: NotificationList) = if (list == NotificationList.General) issues.count { it.id > readThrough } else agentNotices.count { !it.read }
    LaunchedEffect(notifications, issues.firstOrNull()?.id) {
        if (notifications == NotificationList.General) issues.firstOrNull()?.let { model.generalNotifications.markRead(it.id) }
    }

    var explorer by remember { mutableStateOf(false) }
    var deletion by remember { mutableStateOf<HostProfile?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    SideEffect { model.hostEditing = adding || edit != null || deletion != null }
    LaunchedEffect(agentNav) {
        if (agentNav > 0) {
            explorer = false; notifications = null; agentDetails = null; tmuxNavigationClient = null; agentStatus = null
            settings = null; adding = false; edit = null; deletion = null; error = null
        }
    }
    DisposableEffect(model) { onDispose { model.visibleConnection = null; model.visibleConnections = emptySet(); model.hostEditing = false; model.blockInput(appInputOwner, false) } }
    val appModal = notifications != null || agentStatus != null || agentError != null || agentDetails != null || settings != null || adding || edit != null || deletion != null || error != null
    SideEffect { model.blockInput(appInputOwner, appModal) }
    val colors = if (dark) darkColorScheme(
        primary = Color(0xff75aaff), secondary = Color(0xff75aaff),
        primaryContainer = Color(0xff2b4264), secondaryContainer = Color(0xff2b4264),
        background = Color(0xff1e1f22), surface = Color(0xff1e1f22), surfaceTint = Color.Transparent,
        onBackground = Color(0xffdadce0), onSurface = Color(0xffdadce0),
        surfaceVariant = Color(0xff25262a), onSurfaceVariant = Color(0xff9ca1aa), surfaceContainer = Color(0xff25262a), surfaceContainerLow = Color(0xff25262a), surfaceContainerHigh = Color(0xff25262a), surfaceContainerHighest = Color(0xff25262a), surfaceContainerLowest = Color(0xff1e1f22),
        outline = Color(0xff73777f), outlineVariant = Color(0xff3b3d42),
    ) else lightColorScheme(
        primary = Color(0xff2468c9), secondary = Color(0xff2468c9),
        primaryContainer = Color(0xffdbe9ff), secondaryContainer = Color(0xffdbe9ff),
        background = Color(0xfff7f7f8), surface = Color(0xfff7f7f8), surfaceTint = Color.Transparent,
        onBackground = Color(0xff24262b), onSurface = Color(0xff24262b),
        surfaceVariant = Color(0xffeeeef0), onSurfaceVariant = Color(0xff626670), surfaceContainer = Color(0xffeeeef0), surfaceContainerLow = Color(0xffeeeef0), surfaceContainerHigh = Color(0xffeeeef0), surfaceContainerHighest = Color(0xffeeeef0), surfaceContainerLowest = Color.White,
        outline = Color(0xff80848d), outlineVariant = Color(0xffd7d9df),
    )
    val systemAccent = PlatformAccentColor(dark)
    val raw = local.preferences.accent.resolve(dark, systemAccent)
    val bg = if (dark) 0x1e1f22 else 0xf7f7f8
    val selection = if (raw == (if (dark) 0x75aaff else 0x2468c9)) {
        if (dark) 0x2b4264 else 0xdbe9ff
    } else blendAccent(raw, bg, 0.22)
    fun rgb(value: Int) = Color(0xff000000 or value.toLong())
    val readable = readableAccent(raw, listOf(bg, if (dark) 0x25262a else 0xeeeef0, selection))
    // Text and focus use an adjusted color; filled controls retain the raw color.
    val roles = colors.copy(primary = rgb(readable), onPrimary = rgb(onAccentColor(readable)),
        secondary = rgb(readable), onSecondary = rgb(onAccentColor(readable)),
        tertiary = rgb(readable), onTertiary = rgb(onAccentColor(readable)),
        primaryContainer = rgb(selection), onPrimaryContainer = rgb(readable),
        secondaryContainer = rgb(selection), onSecondaryContainer = rgb(readable),
        tertiaryContainer = rgb(selection), onTertiaryContainer = rgb(readable))
    MaterialTheme(colorScheme = roles, shapes = Shapes(
        extraSmall = androidx.compose.foundation.shape.RoundedCornerShape(0.dp), small = androidx.compose.foundation.shape.RoundedCornerShape(0.dp),
        medium = androidx.compose.foundation.shape.RoundedCornerShape(0.dp), large = androidx.compose.foundation.shape.RoundedCornerShape(0.dp),
        extraLarge = androidx.compose.foundation.shape.RoundedCornerShape(0.dp))) {
        CompositionLocalProvider(LocalAppModel provides model, LocalAccentFill provides (rgb(raw) to rgb(onAccentColor(raw))),
            LocalTextSelectionColors provides TextSelectionColors(rgb(readable), rgb(selection))) {
        CliMenuOverlayHost {
        Surface(Modifier.fillMaxSize()) {
          // Inside the theme so the close confirmation matches the app.
          val closeFiles = rememberFilesCloser(model)
          val safeInsets = WindowInsets.systemBars.union(WindowInsets.displayCutout)
          val imeInsets = WindowInsets.ime
          val imeOcclusion = imeInsets.exclude(safeInsets).only(WindowInsetsSides.Bottom)
          CompositionLocalProvider(LocalTerminalOcclusion provides imeOcclusion) {
          BoxWithConstraints(Modifier.fillMaxSize().windowInsetsPadding(safeInsets)) {
            val workspaceMode = maxWidth >= 840.dp
            val mobileLayout = !workspaceMode
            val vibe = local.preferences.vibeMode
            val shell = vibe && model.vibe.screen == VibeScreen.Terminal && selected != null &&
                selected === model.vibe.currentTerminal(connections)
            val toggleMode = {
                if (!vibe && !model.vibe.tabs.wide) model.vibe.go(VibeScreen.Home)
                model.modify { it.copy(preferences = it.preferences.copy(vibeMode = !it.preferences.vibeMode)) }
                explorer = false
            }
            val modeLabel = if (local.preferences.vibeMode) t("vibe.manual") else t("vibe.title")
            WorkspaceInputBlock(model, remember { Any() }, vibe && !shell)
            if (vibe && !shell) SideEffect { model.visibleConnections = emptySet(); model.visibleConnection = null }
            LaunchedEffect(workspaceMode) { if (workspaceMode) { explorer = false; notifications = null } }
            if (!workspaceMode && !vibe) {
                val visible = if (!vibe && !explorer && inputBlocks.isEmpty() && selectedFiles == null) setOfNotNull(selected) else emptySet()
                SideEffect { model.visibleConnections = visible }
            }
            Column(Modifier.fillMaxSize().windowInsetsPadding(imeInsets)
                .onGloballyPositioned { availableBounds = it.boundsInWindow() }) {
                val header: @Composable () -> Unit = {
                    if (mobileLayout && !vibe) MobileHeader(selected?.host?.alias, explorer || selected == null, { explorer = !explorer },
                        { selected?.let { explorer = false; tmuxNavigationClient = it } }, menu = {
                            key(selected) {
                                val client = selected
                                val actions = buildList<Pair<String, () -> Unit>> {
                                    add(modeLabel to toggleMode)
                                    if (client != null) {
                                        add(t(if (local.preferences.mobilePaneToolbarVisible) "input.collapse_pane_tools" else "input.expand_pane_tools") to {
                                            model.modify { it.copy(preferences = it.preferences.copy(mobilePaneToolbarVisible = !it.preferences.mobilePaneToolbarVisible)) }
                                        })
                                        addAll(hostConnectionActions(client, model))
                                    }
                                    add(t("common.settings") to { settings = SettingsLaunch(null) })
                                }
                                MobileHeaderMenu(client?.let { tr("mobile.connection_menu", it.host.alias) } ?: t("common.more_options"), actions)
                            }
                        }, notification = {
                            for (list in listOf(NotificationList.Session, NotificationList.General)) {
                                MobileNotificationButton(list, unread(list), {
                                    restoreNotificationFocus = captureFocus()
                                    model.blockInput(appInputOwner, true)
                                    notifications = list
                                }) { anchor ->
                                    if (notifications == list) MobileNotifications(list, model, availableBounds, anchor, restoreNotificationFocus) { notifications = null }
                                }
                            }
                        }, hostActions = {
                            val client = selected
                            if (client != null && local.preferences.agentStatus.statusBar) key(client) {
                                AgentStatusChip(client, local.preferences.agentStatus) { agentStatus = client }
                            }
                            if (files != null && client != null) OpenFilesButton(model, client, selectedFiles != null)
                        })
                    val maintenanceError by model.backgroundConnectionError.collectAsState()
                    maintenanceError?.let { Text(it, Modifier.fillMaxWidth().padding(horizontal = 12.dp), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                }
                if (!mobileLayout || vibe || explorer || selected == null || selectedFiles != null) header()
                if (vibe) Box(Modifier.weight(1f)) {
                    // Even the internal TextField/scroll savers must stay out of Android's saved state.
                    CompositionLocalProvider(androidx.compose.runtime.saveable.LocalSaveableStateRegistry provides null) {
                        VibeWorkspace(model, toggleMode, { settings = SettingsLaunch(null) },
                            { host -> model.hostEditing = true; if (host == null) adding = true else edit = host })
                    }
                } else Box(Modifier.weight(1f)) {
                    val wide = workspaceMode
                    Row(Modifier.fillMaxSize()) {
                        if (wide || selected == null || explorer) {
                            Column(if (wide) Modifier.width(272.dp).fillMaxHeight() else Modifier.fillMaxSize()) {
                                if (wide) {
                                    WorkspaceSectionHeader(t("common.hosts"), leading = { MobileAppIcon(); Spacer(Modifier.width(8.dp)) }) {
                                        BorderedButton({ model.hostEditing = true; adding = true }) { Text(t("host.add_short")) }
                                    }
                                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                                } else Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Text(t("common.hosts"), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                                    BorderedButton({ model.hostEditing = true; adding = true }) { Text(t("host.add_short")) }
                                }
                                // A host opens only with a stored credential; otherwise its editor asks for one.
                                fun withCredential(host: HostProfile, action: () -> Unit) {
                                    try {
                                        if (model.credentials.read(host.credentialRef) == null) {
                                            model.hostEditing = true
                                            edit = host
                                            error = t("host.credentials_hint")
                                        } else action()
                                    } catch (_: Exception) { error = t("app.secure_storage_open_failed") }
                                }
                                // Wide: one list where each host row carries its own collapsible session tree.
                                LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(8.dp), verticalArrangement = Arrangement.spacedBy(0.dp)) {
                                    if (local.hosts.isEmpty()) item { Text(t("host.empty_state"), Modifier.padding(12.dp)) }
                                    items(local.hosts.sortedWith(compareByDescending<HostProfile> { it.favorite }.thenByDescending { it.lastConnected }), key = { it.id }) { host ->
                                        val hostExpanded = wide && host.id in expandedHosts
                                        val activeHost = wide && selected?.host?.id == host.id
                                        Column(Modifier.fillMaxWidth()) {
                                            // A collapsed host stands in for the current tab's session row.
                                            Column(Modifier.fillMaxWidth()
                                                .then(if (activeHost) Modifier.background(MaterialTheme.colorScheme.secondaryContainer) else Modifier)
                                                .currentFrame(activeHost && !hostExpanded).padding(12.dp)) {
                                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                                    if (wide) IconButton({ if (hostExpanded) model.collapseHost(host.id) else withCredential(host) { model.expandHost(host) } },
                                                        Modifier.size(40.dp).semantics { contentDescription = tr("common.label_state", host.alias, if (hostExpanded) t("common.collapse") else t("common.expand")) }) {
                                                        UiGlyph(if (hostExpanded) UiIcons.chevronDown else UiIcons.chevronRight)
                                                    }
                                                    if (host.favorite) Icon(UiIcons.star, t("host.favorite"), Modifier.size(20.dp))
                                                    Text(host.alias, style = MaterialTheme.typography.titleMedium)
                                                }
                                                Text("${host.username}@${host.hostname}:${host.port}", style = MaterialTheme.typography.bodySmall)
                                                if (host.lastConnected != 0L) Text(t("host.last_connected") + java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.SHORT, java.text.DateFormat.SHORT).format(java.util.Date(host.lastConnected)), style = MaterialTheme.typography.labelSmall)
                                                Row(verticalAlignment = Alignment.CenterVertically) {
                                                    BorderedButton({ withCredential(host) { model.open(host); explorer = false } }) { Text(t("common.connect")) }
                                                    Spacer(Modifier.weight(1f))
                                                    TreeMenu(tr("common.menu_for", host.alias), listOf(t("common.edit") to { model.hostEditing = true; edit = host }, t("agent.integration") to { connections.lastOrNull { it.host.id == host.id }?.let { agentDetails = it to null } ?: run { error = t("workspace.connect_host_first") } }, t("workspace.delete_ellipsis") to { model.hostEditing = true; deletion = host }))
                                                }
                                            }
                                            if (hostExpanded) HostSessionTree(host, hostTreeSource(host.id, connections, selected, hostProbes), local.preferences, model) { client, pane -> agentDetails = client to pane }
                                            HorizontalDivider()
                                        }
                                    }
                                }
                                if (local.preferences.agentStatus.sidebar) {
                                    key(selected) { AgentStatusSidebar(selected, local.preferences.agentStatus, saveHeight = { percent ->
                                        model.modify { it.copy(preferences = it.preferences.copy(agentStatus = it.preferences.agentStatus.copy(sidebarHeightPercent = percent))) }
                                    }) {
                                        agentStatus = selected
                                    } }
                                }
                            }
                            if (wide) VerticalDivider(color = MaterialTheme.colorScheme.outline)
                        }
                        if (wide || (selected != null && !explorer)) {
                            Box(Modifier.weight(1f).fillMaxHeight()) {
                                if (workspaceMode) WorkspaceContent(model, local.preferences, { client, pane -> agentDetails = client to pane },
                                    openShortcutSettings = { settings = SettingsLaunch(SettingsCategory.Shortcuts) })
                                else if (selected != null) key(selected) {
                                    val client = selected!!
                                    val mobileTabs: @Composable () -> Unit = { MobileConnectionTabs(connections, selected, mobileTabState,
                                        { model.selectConnection(it); explorer = false }, { closeFiles(model.filesKey(it)) { model.removeConnection(it) } }) }
                                    // The tab strip stays below the browser so other tabs remain one tap away.
                                    val browser = selectedFiles
                                    if (browser != null) Column(Modifier.fillMaxSize()) {
                                        Box(Modifier.weight(1f).fillMaxWidth()) { TabFilePanel(model, browser, back = true) }
                                        mobileTabs()
                                    } else ConnectionScreen(client, local.preferences, model, { agentDetails = client to it },
                                        mobileHeader = header, mobileTabs = mobileTabs,
                                        openNavigation = tmuxNavigationClient === client, onNavigationOpened = { tmuxNavigationClient = null },
                                        openShortcutSettings = { settings = SettingsLaunch(SettingsCategory.Shortcuts) }) {
                                        model.selected.value === client && (wide || !explorer) &&
                                            notifications == null && agentStatus == null && agentError == null && agentDetails == null && settings == null && !adding && edit == null && deletion == null && error == null
                                    }
                                }
                                else Column(Modifier.align(Alignment.Center).padding(24.dp)) {
                                    Text("Keep the CLI.", style = MaterialTheme.typography.headlineMedium)
                                    Text(t("app.tagline"), style = MaterialTheme.typography.bodyLarge)
                                    Spacer(Modifier.height(12.dp))
                                    Text(t("workspace.connect_hint"))
                                }
                            }
                        }
                    }
                }
                if (workspaceMode && !vibe) Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    BorderedButton(toggleMode) { Text(modeLabel) }
                    val status = selected?.status?.collectAsState()?.value
                    selected?.let { InfoBadge(displayTreeText(it.host.alias), Modifier.widthIn(max = 120.dp)) }
                    Spacer(Modifier.width(8.dp))
                    Text(listOfNotNull(status?.phase?.displayLabel(), selected?.let { client ->
                        val remote by client.remote.collectAsState(); val session by client.session.collectAsState(); val pane by client.pane.collectAsState()
                        remote.targetLabel(session, pane)
                    }, status?.message?.takeIf { status.phase in setOf(Phase.Failed, Phase.Reconnecting, Phase.MissingSession) }).filter { it.isNotEmpty() }.distinct().joinToString(" · "),
                        Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelSmall)
                    selected?.takeIf { local.preferences.agentStatus.statusBar }?.let { client -> key(client) {
                        AgentStatusChip(client, local.preferences.agentStatus, wide = true) { agentStatus = client }
                    } }
                    selected?.let { client ->
                        if (files != null) OpenFilesButton(model, client, selectedFiles != null)
                        HostConnectionMenu(client, model)
                    }
                    for (list in listOf(NotificationList.Session, NotificationList.General)) {
                        MobileNotificationButton(list, unread(list), { notifications = list }) { }
                    }
                    BorderedButton({ settings = SettingsLaunch(null) }) { Text(t("common.settings")) }
                }
            }
        if (selectedFiles != null || selected == null || explorer || settings != null || notifications != null || agentStatus != null || agentDetails != null) SideEffect { model.visibleConnection = null }
        agentDetails?.let { (client, pane) -> AgentDetails(client, model, pane) { agentDetails = null } }
        if (!mobileLayout) when (notifications) {
            NotificationList.Session -> AgentNotifications(model) { notifications = null }
            NotificationList.General -> AlertDialog(onDismissRequest = { notifications = null }, title = { Text(t("notification.general")) },
                text = { androidx.compose.foundation.lazy.LazyColumn {
                    if (issues.isEmpty()) item { Text(t("agent.no_notifications_received")) }
                    items(issues.size, key = { issues[it].id }) { GeneralNoticeRow(issues[it]); HorizontalDivider() }
                } }, confirmButton = { BorderedButton({ notifications = null }) { Text(t("common.close")) } })
            null -> Unit
        }
        agentStatus?.takeIf { it === selected && it in connections }?.let { target ->
            if (mobileLayout) AgentStatusSheet(target, local.preferences.agentStatus) { agentStatus = null }
            else AgentStatusDialog(target, local.preferences.agentStatus) { agentStatus = null }
        }
        agentError?.let { message -> AlertDialog(onDismissRequest = { model.agentNavigationError.value = null }, text = { Text(message) }, confirmButton = { BorderedButton({ model.agentNavigationError.value = null }) { Text(t("common.close")) } }) }
        if (adding || edit != null) HostEditor(model, edit, mobileLayout, { adding = false; edit = null })
        settings?.let { SettingsScreen(model, mobileLayout, it.category) { settings = null } }
        deletion?.let { host -> ConfirmDialog(t("host.delete"), tr("host.delete_confirm", host.alias), {
            try {
                model.credentials.delete(host.credentialRef)
                model.modify { it.copy(hosts = it.hosts.filter { h -> h.id != host.id }, sessionPresets = it.sessionPresets - host.id) }
                deletion = null
            } catch (_: Exception) { error = t("host.delete_credentials_failed") }
        }, { deletion = null }) }
        error?.let { message -> AlertDialog(onDismissRequest = { error = null }, title = { Text(t("common.error")) }, text = { Text(message) }, confirmButton = { BorderedButton({ error = null }) { Text(t("common.close")) } }) }
          }
          }
        }
        }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun ConnectionScreen(client: ClientConnection, preferences: Preferences, model: AppModel, showAgents: (String) -> Unit, workspace: Boolean = false, sharedFocus: TerminalFocus? = null,
    mobileHeader: @Composable () -> Unit = {}, mobileTabs: @Composable () -> Unit = {},
    openNavigation: Boolean = false, onNavigationOpened: () -> Unit = {}, openShortcutSettings: () -> Unit = {}, inputAllowed: () -> Boolean) {
    // A workspace group on a wide screen, otherwise the narrow Android layout.
    val mobileLayout = !workspace
    val status by client.status.collectAsState()
    val remote by client.remote.collectAsState()
    val refreshing by client.refreshing.collectAsState()
    val expanded = remember(client) { mutableStateMapOf<String, Boolean>() }
    val session by client.session.collectAsState()
    val pane by client.pane.collectAsState()
    val trust by client.trustRequest.collectAsState()
    val notice by client.notice.collectAsState()
    val tmuxProblem by client.tmuxProblem.collectAsState()
    var tmuxDetails by remember(tmuxProblem) { mutableStateOf(false) }
    var navigation by remember { mutableStateOf(false) }
    LaunchedEffect(openNavigation) { if (openNavigation) { navigation = true; onNavigationOpened() } }
    val navigationSheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    LaunchedEffect(navigation, mobileLayout) {
        if (mobileLayout && navigation) {
            snapshotFlow { navigationSheet.hasExpandedState }.first { it }
            navigationSheet.show()
        }
    }
    var namePrompt by remember { mutableStateOf<NamePrompt?>(null) }
    var deletion by remember { mutableStateOf<Pair<String, () -> Unit>?>(null) }
    val agentNav by model.agentNavigation.collectAsState()
    LaunchedEffect(agentNav) {
        if (agentNav > 0) {
            navigation = false; tmuxDetails = false; namePrompt = null; deletion = null
        }
    }
    val localFocus = remember(client) { TerminalFocus() }
    val terminalFocus = sharedFocus ?: localFocus
    val composer = remember(client, model) { model.composer(client) }
    val composerOpen by composer.opened.collectAsState()
    val modalOwner = remember { Any() }
    val composerOwner = remember { Any() }
    WorkspaceInputBlock(model, modalOwner, (mobileLayout && navigation) || tmuxDetails || namePrompt != null || deletion != null || trust != null || notice != null)
    WorkspaceInputBlock(model, composerOwner, composerOpen && !workspace)
    val blocks by model.inputBlocks.collectAsState()
    val terminalContextAllowed = {
        // Observe Compose state for button/bridge updates; the flow also closes the pre-recomposition input race.
        inputAllowed() && !composerOpen && !composer.opened.value && !(mobileLayout && navigation) && !tmuxDetails && namePrompt == null && deletion == null &&
            client.trustRequest.value == null && client.notice.value == null
    }
    val terminalBaseAllowed = { terminalContextAllowed() && status.acceptsInput && client.status.value.acceptsInput }
    val terminalInputAllowed = { terminalBaseAllowed() && blocks.isEmpty() && !model.inputBlocked() }
    terminalFocus.inputAllowed = terminalInputAllowed
    terminalFocus.keyboardAllowed = { terminalContextAllowed() && blocks.isEmpty() && !model.inputBlocked() }
    if (!workspace) SideEffect { model.visibleConnection = client.takeIf { terminalInputAllowed() } }
    DisposableEffect(client) { onDispose { if (model.visibleConnection === client) model.visibleConnection = null } }
    if (!workspace) PlatformInputRegistration(client, preferences, terminalInputAllowed)
    val currentPane = remote.panes.firstOrNull { it.id == pane }
    val canBrowse = status.phase in setOf(Phase.Ready, Phase.Selecting, Phase.MissingSession)
    val statusDetail = if (status.phase in setOf(Phase.Failed, Phase.Reconnecting, Phase.MissingSession) || status.canStopRetrying) displayTreeText(status.message) else ""
    val agentNotices by model.agentNotifications.collectAsState()
    val presets = model.local.collectAsState().value.sessionPresets[client.host.id].orEmpty()
    val treeRemote = remote.forPresetList(presets, canBrowse)
    val hierarchy = treeRemote.hierarchyRows(preferences.showAllHierarchy)
    val navigationContent: @Composable (Modifier) -> Unit = { modifier ->
        Column(modifier.heightIn(max = 480.dp).verticalScroll(rememberScrollState())) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(t("common.sessions"), Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
                TextButton({ namePrompt = NamePrompt(t("workspace.create_session")) { model.createSession(client, it) } }, enabled = canBrowse, modifier = Modifier.semantics { contentDescription = t("workspace.create_session") }) { UiGlyph(UiIcons.plus) }
                TooltipBox(positionProvider = TooltipDefaults.rememberPlainTooltipPositionProvider(), tooltip = { PlainTooltip { Text(t("workspace.refresh_sessions")) } }, state = rememberTooltipState()) {
                    IconButton({ client.refresh() }, enabled = canBrowse && !refreshing, modifier = Modifier.semantics { contentDescription = t("workspace.refresh_sessions") }) { UiGlyph(UiIcons.refresh) }
                }
            }
            if (status.phase == Phase.Shell) Text(t("workspace.plain_ssh_no_tmux_list"), Modifier.padding(16.dp))
            else if (remote.sessions.isEmpty() && presets.isEmpty()) Text(if (canBrowse) t("workspace.no_sessions_create_one") else t("workspace.waiting_list"), Modifier.padding(16.dp))
            hierarchy.forEach { row ->
                key(row.key) { HierarchyEntry(row, 0, client, remote, session, pane, expanded, canBrowse, agentNotices, showAgents,
                    { namePrompt = it }, { title, action -> deletion = title to action },
                    { s, w, p -> if (model.workspaceEnabled) model.openSession(client, s, w, p) else client.selectTarget(s, w, p) }) }
            }
            PresetRows(model, client.host, client, treeRemote, presets, enabled = status.phase != Phase.Shell)
        }
    }
    val header: @Composable () -> Unit = {
        if (mobileLayout) {
            mobileHeader()
            if (status.phase != Phase.Ready && !(status.phase == Phase.Restoring && !status.showsConnectionProgress)) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(listOf(status.phase.displayLabel(), statusDetail).filter { it.isNotEmpty() }.distinct().joinToString(" · "),
                        Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelSmall)
                    if (status.phase == Phase.Shell && tmuxProblem != null) TmuxInfoButton { tmuxDetails = true }
                }
            }
        }
        if (mobileLayout && preferences.mobilePaneToolbarVisible) TmuxPaneToolbar(client, { terminalFocus.request() }) { target ->
            deletion = tr("common.pane_number", remote.panes.firstOrNull { it.id == target }?.treeLabel()?.title ?: t("workspace.title_unknown")) to { client.manage(TmuxCommand.killPane(target)) }
        }
        if (!status.retryExhausted && (status.canRetryNow || status.canStopRetrying)) {
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (status.canRetryNow) BorderedButton({ client.retryNow() }) { Text(t("workspace.retry_refresh")) }
                if (status.canStopRetrying) BorderedButton({ client.stopRetrying() }) { Text(t("workspace.stop_retrying")) }
            }
        }
        Box(Modifier.fillMaxWidth().height(4.dp)) {
            if (status.showsConnectionProgress) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        if (currentPane?.mode?.isNotBlank() == true) Text(tr("workspace.tmux_scroll_note", currentPane.mode), Modifier.padding(8.dp), style = MaterialTheme.typography.labelSmall)
    }
    val terminal: @Composable () -> Unit = {
        Box(Modifier.fillMaxSize().background(Color(0xff11151b))) {
            CompositionLocalProvider(LocalTerminalFocus provides terminalFocus) {
                PlatformTerminal(client, preferences, Modifier.fillMaxSize())
            }
            if (status.retryExhausted) {
                Surface(Modifier.align(Alignment.Center).padding(12.dp), shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.surfaceContainer) {
                    Column(Modifier.padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(t("workspace.reconnection_failed"), style = MaterialTheme.typography.titleMedium)
                        Spacer(Modifier.height(8.dp))
                        Button({ client.retryNow() }) { Text(t("workspace.try_reconnecting_again")) }
                    }
                }
            }
            TimedSnackbar(client.inputNotice, Modifier.align(Alignment.BottomCenter))
        }
    }
    if (mobileLayout) MobileTerminalLayout(header, terminal, mobileTabs) {
        TerminalShortcutBar(client, preferences, terminalBaseAllowed, terminalFocus, mobileLayout, composer::open,
            mobileShortcutBarTwoRows = preferences.mobileShortcutBarTwoRows, keyboardAlwaysVisible = preferences.androidKeyboardAlwaysVisible,
            inputGate = model, openShortcutSettings = openShortcutSettings)
    } else Column(Modifier.fillMaxSize()) {
        header()
        Box(Modifier.weight(1f).fillMaxWidth()) { terminal() }
    }
    if (mobileLayout && composerOpen) {
        DisposableEffect(composer) { onDispose { model.blockInput(composerOwner, false); if (model.selected.value === client && inputAllowed()) terminalFocus.request() } }
        TextInputDialog(composer, terminalFocus, { model.selected.value === client && inputAllowed() }, status.acceptsInput,
            composerSession(client, composer))
    }
    if (mobileLayout && navigation) ModalBottomSheet(onDismissRequest = { navigation = false }, sheetState = navigationSheet) {
        // A weighted child needs a finite height before the sheet computes its anchors.
        // Keep the return action visible when the keyboard or landscape reduces the space.
        Column(Modifier.fillMaxWidth().heightIn(max = 600.dp)) {
            Text(t("workspace.tmux_sessions_windows"), Modifier.padding(horizontal = 16.dp), style = MaterialTheme.typography.titleMedium)
            navigationContent(Modifier.weight(1f, fill = false))
            BorderedButton({ navigation = false }, modifier = Modifier.fillMaxWidth()) { Text(t("mobile.return_to_terminal")) }
        }
    }
    trust?.let { request ->
        AlertDialog(onDismissRequest = { client.trustRequest.value = null; client.disconnect() }, title = { Text(t("host.first_connection")) },
            text = { Column { Text(request.endpoint); Spacer(Modifier.height(8.dp)); SelectionContainer { Text(request.fingerprint) }; Spacer(Modifier.height(8.dp)); Text(t("host.compare_fingerprint")) } },
            confirmButton = { BorderedButton({ client.trust() }) { Text(t("host.trust_and_connect")) } }, dismissButton = { BorderedButton({ client.trustRequest.value = null; client.disconnect() }) { Text(t("common.cancel")) } })
    }
    namePrompt?.let { p -> NameDialog(p.title, { p.accept(it); namePrompt = null }, { namePrompt = null }, p.initial) }
    if (tmuxDetails && status.phase == Phase.Shell) tmuxProblem?.let {
        TmuxFailureDialog(client.host, it) { tmuxDetails = false }
    }
    deletion?.let { (target, action) -> ConfirmDialog(tr("common.delete_named", target), t("workspace.delete_remote_confirm"), { action(); deletion = null }, { deletion = null }) }
    notice?.let { message -> AlertDialog(onDismissRequest = { client.notice.value = null }, text = { Text(message) }, confirmButton = { BorderedButton({ client.notice.value = null }) { Text(t("common.close")) } }) }
}

/** Switches the selected tab between its terminal and its SFTP browser. */
@Composable private fun OpenFilesButton(model: AppModel, client: ClientConnection, shown: Boolean) {
    BorderedButton({ if (shown) model.showTerminal(model.filesKey(client)) else model.showFiles(client) },
        modifier = Modifier.semantics { selected = shown }.then(if (shown) Modifier.background(MaterialTheme.colorScheme.secondaryContainer) else Modifier),
        contentPadding = PaddingValues(horizontal = 8.dp)) {
        Text("SFTP", style = MaterialTheme.typography.labelMedium)
    }
}

@Composable private fun hostConnectionActions(client: ClientConnection, model: AppModel): List<Pair<String, () -> Unit>> {
    val status by client.status.collectAsState()
    val hostId = client.host.id
    return buildList {
        if (model.fileTabs != null) add(t("files.open") to { model.showFiles(client) })
        if (!status.canRetryNow) add(t("workspace.reconnect") to { model.reconnectSelected(client, hostId) })
        add(t("common.disconnect") to { model.disconnectSelected(client, hostId) })
    }
}

@Composable private fun HostConnectionMenu(client: ClientConnection, model: AppModel) {
    TreeMenu(tr("mobile.connection_menu", client.host.alias), hostConnectionActions(client, model))
}

@Composable internal fun HierarchyEntry(row: HierarchyRow, depth: Int, client: ClientConnection, remote: RemoteState,
    session: String?, pane: String?, expanded: MutableMap<String, Boolean>, enabled: Boolean, notices: List<AgentNotice>,
    showAgents: (String) -> Unit, prompt: (NamePrompt) -> Unit, delete: (String, () -> Unit) -> Unit,
    selectTarget: (String, String?, String?) -> Unit = client::selectTarget, selectable: Boolean = enabled,
    currentSession: String? = null) {
    val model = LocalAppModel.current
    val sessionName = remote.sessions.firstOrNull { it.id == row.session }?.name
    var registering by remember(client, row.key) { mutableStateOf(false) }
    val presets = if (model != null && row.kind == TreeKind.Session) model.local.collectAsState().value.sessionPresets[client.host.id].orEmpty() else emptyMap()
    val preset = sessionName != null && sessionName in presets
    val openingPreset = preset && model != null && model.openingPresets.collectAsState().value[client.host.id] == sessionName
    if (registering && model != null && sessionName != null) {
        PresetDialog(model, client.host.id, null, sessionName, "", client, row.session) { registering = false }
    }
    val actions = buildList<Pair<String, () -> Unit>> {
        if (row.kind == TreeKind.Session) {
            if (model != null && sessionName != null) {
                if (!isVibeManager(sessionName)) {
                    val generation = client.generation
                    add(t("vibe.open_session") to { model.openVibeSession(client, generation, row.session, sessionName) })
                }
                if (preset) add(t("presets.remove") to { model.removePreset(client.host.id, sessionName) })
                else add(t("presets.register") to { registering = true })
            }
            model?.takeIf { it.fileTabs != null }?.let { app ->
                add(t("files.open") to { app.openFiles(client.host, row.session, pane.takeIf { session == row.session }, remote.sessions.find { it.id == row.session }?.name) })
            }
            add(t("workspace.create_window_ellipsis") to { prompt(NamePrompt(t("workspace.create_window")) { client.manage(TmuxCommand.newWindow(row.session, it)) }) })
            add(t("workspace.rename_session_ellipsis") to { prompt(NamePrompt(t("workspace.rename_session"), remote.sessions.firstOrNull { it.id == row.session }?.name.orEmpty()) {
                client.manage(TmuxCommand.renameSession(row.session, it)) }) })
            add(t("workspace.delete_session") to { delete(tr("common.session_number", row.label.title)) { client.manage(TmuxCommand.killSession(row.session)) } })
        }
        if (row.kind != TreeKind.Pane) row.window?.let { w ->
            add(t("workspace.rename_window_ellipsis") to { prompt(NamePrompt(t("workspace.rename_window"), remote.windows.firstOrNull { it.id == w }?.name.orEmpty()) {
                client.manage(TmuxCommand.renameWindow(w, it)) }) })
            add(t("workspace.delete_window") to { delete(t("common.window")) { client.manage(TmuxCommand.killWindow(w)) } })
        }
        remote.panes.firstOrNull { it.window == row.window && it.active }?.id?.let { p ->
            listOf(true to t("workspace.split_pane_horizontally"), false to t("workspace.split_pane_vertically")).forEach { (horizontal, label) ->
                add(label to { client.selectTarget(row.session, row.window, p); client.manage(TmuxCommand.split(p, horizontal)) })
            }
            add(t("workspace.rename_pane_ellipsis") to { prompt(NamePrompt(t("workspace.rename_pane"), remote.panes.firstOrNull { it.id == p }?.title.orEmpty()) {
                client.manage(TmuxCommand.renamePane(p, it)) }) })
            add(t("workspace.delete_pane") to { delete(tr("common.pane_number", row.label.title)) { client.manage(TmuxCommand.killPane(p)) } })
        }
    }
    TreeRow(row.label, depth, row.selected(remote, session, pane), if (row.children.isEmpty()) null else expanded[row.key] == true,
        { expanded[row.key] = expanded[row.key] != true }, {
            if (preset && model != null) {
                model.openPreset(client.host, sessionName, client)
            } else selectTarget(row.session, row.window, row.pane)
        }, enabled, actions,
        status = { row.window?.let { window ->
            val snapshot by client.agents.collectAsState()
            AgentBadge(snapshot.panelState(window, client.agentEndpoint, notices, System.currentTimeMillis())) { showAgents(window) }
        } }, selectable = selectable,
        current = row.kind == TreeKind.Session && row.session == currentSession, preset = preset, openingPreset = openingPreset)
    if (expanded[row.key] == true) row.children.forEach { child ->
        key(child.key) { HierarchyEntry(child, depth + 1, client, remote, session, pane, expanded, enabled, notices, showAgents, prompt, delete, selectTarget, selectable, currentSession) }
    }
}

@Composable internal fun TreeMenu(label: String, actions: List<Pair<String, () -> Unit>>, enabled: Boolean = true) {
    var menu by remember { mutableStateOf(false) }
    val model = LocalAppModel.current
    val owner = remember { Any() }
    if (model != null) WorkspaceInputBlock(model, owner, menu)
    Box(Modifier.size(48.dp)) {
        IconButton({ menu = true }, enabled = enabled, modifier = Modifier.size(48.dp).semantics { contentDescription = label }) { UiGlyph(UiIcons.more) }
        DropdownMenu(menu, { menu = false; model?.blockInput(owner, false) }) {
            actions.forEach { (text, action) -> DropdownMenuItem(text = { FileActionLabel(text) }, onClick = { menu = false; model?.blockInput(owner, false); action() }) }
        }
    }
}
@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun TreeRow(label: TreeLabel, depth: Int, active: Boolean, expanded: Boolean?, toggle: () -> Unit,
    select: () -> Unit, enabled: Boolean, actions: List<Pair<String, () -> Unit>>, status: @Composable () -> Unit = {},
    selectable: Boolean = enabled, current: Boolean = false, preset: Boolean = false, openingPreset: Boolean = false) {
    val guideColor = MaterialTheme.colorScheme.outlineVariant
    val background = when {
        active -> MaterialTheme.colorScheme.secondaryContainer
        depth == 0 -> MaterialTheme.colorScheme.onSurface.copy(alpha = 0.06f)
            .compositeOver(MaterialTheme.colorScheme.surfaceContainer)
        else -> Color.Transparent
    }
    // The current tab's session row is framed; other selected rows keep only the fill.
    Row(Modifier.fillMaxWidth().background(background).currentFrame(current).drawBehind {
        repeat(depth) { level ->
            val x = (level * 20 + 4).dp.toPx()
            drawLine(guideColor, androidx.compose.ui.geometry.Offset(x, 0f), androidx.compose.ui.geometry.Offset(x, size.height), 1.dp.toPx())
        }
    }.padding(start = (depth * 20).dp).semantics { selected = active }, verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f)) {
            TooltipBox(positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
                tooltip = { PlainTooltip { Text(label.fullText) } }, state = rememberTooltipState(), modifier = Modifier.fillMaxWidth()) {
                TextButton(select, enabled = selectable && !openingPreset, shape = RectangleShape, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .semantics {
                        contentDescription = label.fullText
                        if (openingPreset) stateDescription = t("presets.connecting")
                    }) {
                    Column(Modifier.fillMaxWidth().clearAndSetSemantics {}) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            if (preset) PresetStar()
                            Text(label.title, Modifier.weight(1f, fill = false), maxLines = 1, overflow = TextOverflow.Ellipsis,
                                fontSize = if (depth < 2) 16.sp else 14.sp,
                                lineHeight = if (depth < 2) 22.sp else 19.sp,
                                fontWeight = if (depth < 2) FontWeight.Bold else FontWeight.Medium)
                            if (openingPreset) PresetProgress()
                        }
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            if (label.subtitle.isNotEmpty()) Text(label.subtitle, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                                fontSize = 12.sp, lineHeight = 17.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            InfoBadge(label.detail, Modifier.widthIn(max = 124.dp).then(if (label.subtitle.isEmpty()) Modifier else Modifier.weight(1f, fill = false)))
                        }
                    }
                }
            }
        }
        if (expanded != null) IconButton(toggle, modifier = Modifier.size(48.dp).semantics { contentDescription = tr("common.label_state", label.fullText, if (expanded) t("common.collapse") else t("common.expand")) }) { UiGlyph(if (expanded) UiIcons.chevronDown else UiIcons.chevronRight) }
        Column(Modifier.align(Alignment.Top), horizontalAlignment = Alignment.End) {
            TreeMenu(tr("common.menu_for", label.fullText), actions, enabled)
            status()
        }
    }
}

@Composable private fun HostEditor(model: AppModel, original: HostProfile?, mobileLayout: Boolean, dismiss: () -> Unit) {
    var alias by remember { mutableStateOf(original?.alias ?: "") }
    var hostname by remember { mutableStateOf(original?.hostname ?: "") }
    var port by remember { mutableStateOf((original?.port ?: 22).toString()) }
    var username by remember { mutableStateOf(original?.username ?: "") }
    var auth by remember { mutableStateOf(original?.auth ?: AuthKind.Password) }
    var password by remember { mutableStateOf("") }
    var privateKey by remember { mutableStateOf("") }
    var passphrase by remember { mutableStateOf("") }
    var showPassword by remember(auth) { mutableStateOf(false) }
    var favorite by remember { mutableStateOf(original?.favorite ?: false) }
    var generatedPublic by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val copyPublicKey = rememberPublicKeyCopier()
    EditorDialog(mobileLayout, onDismissRequest = dismiss, title = { Text(if (original == null) t("host.add") else t("host.edit")) }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(0.dp)) {
            OutlinedTextField(alias, { alias = it }, label = { Text(t("host.alias")) }, singleLine = true)
            OutlinedTextField(hostname, { hostname = it }, label = { Text(t("host.host_ip")) }, singleLine = true)
            Row {
                OutlinedTextField(port, { port = it }, label = { Text(t("host.port")) }, singleLine = true, modifier = Modifier.width(90.dp))
                Spacer(Modifier.width(8.dp))
                OutlinedTextField(username, { username = it }, label = { Text(t("host.username")) }, singleLine = true)
            }
            Row(verticalAlignment = Alignment.CenterVertically) { AccentCheckbox(favorite, { favorite = it }); Text(t("host.favorite")) }
            Row { FilterChip(auth == AuthKind.Password, { auth = AuthKind.Password }, label = { Text(t("host.password")) }); Spacer(Modifier.width(8.dp)); FilterChip(auth == AuthKind.PrivateKey, { auth = AuthKind.PrivateKey }, label = { Text(t("host.private_key")) }) }
            val passwordTransformation = if (showPassword) VisualTransformation.None else PasswordVisualTransformation()
            val showPasswordControl: @Composable () -> Unit = {
                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(showPassword, role = Role.Checkbox, onValueChange = { showPassword = it }), verticalAlignment = Alignment.CenterVertically) {
                    AccentCheckbox(showPassword, onCheckedChange = null, modifier = Modifier.padding(12.dp))
                    Text(t("host.show_password"))
                }
            }
            if (auth == AuthKind.Password) {
                OutlinedTextField(password, { password = it }, label = { Text(if (original == null) t("host.password") else t("host.new_password_hint")) }, visualTransformation = passwordTransformation, singleLine = true)
                showPasswordControl()
            }
            else {
                ImportKeyButton({ privateKey = it; generatedPublic = null }, { error = it })
                Text(if (privateKey.isEmpty()) t("host.supported_key_types") else t("host.private_key_imported"), style = MaterialTheme.typography.labelSmall)
                OutlinedTextField(passphrase, { passphrase = it }, label = { Text(t("host.passphrase")) }, visualTransformation = passwordTransformation, singleLine = true)
                showPasswordControl()
                BorderedButton({ try { val generated = model.keys.ed25519(); privateKey = generated.credential.privateKey; passphrase = ""; generatedPublic = generated.publicKey } catch (_: Exception) { error = t("host.key_generation_failed") } }) { Text(t("host.generate_ed25519_key")) }
                if (privateKey.isNotEmpty() || original?.auth == AuthKind.PrivateKey) {
                    Text(t("host.public_key_hint"))
                    BorderedButton({
                        try {
                            val credential = if (privateKey.isNotEmpty()) Credential(privateKey = privateKey, passphrase = passphrase)
                                else requireNotNull(model.credentials.read(original!!.credentialRef)).let { if (passphrase.isNotEmpty()) Credential(it.password, it.privateKey, passphrase) else it }
                            copyPublicKey(generatedPublic ?: model.keys.publicKey(credential))
                        } catch (_: Exception) { error = t("host.public_key_read_failed") }
                    }) { Text(t("host.copy_public_key")) }
                }
            }
            Text(model.storageDescription, style = MaterialTheme.typography.labelSmall)
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        }
    }, confirmButton = {
        BorderedButton({
            try {
                val id = original?.id ?: UUID.randomUUID().toString()
                val profile = HostProfile(id, alias.trim(), hostname.trim(), port.toInt(), username.trim(), auth, original?.credentialRef ?: id, favorite, original?.lastConnected ?: 0, original?.lastSession, original?.lastPane)
                val changed = (auth == AuthKind.Password && password.isNotEmpty()) || (auth == AuthKind.PrivateKey && (privateKey.isNotEmpty() || passphrase.isNotEmpty()))
                if (original == null || original.auth != auth) require(changed)
                if (changed) {
                    val previous = if (original == null) Credential() else requireNotNull(model.credentials.read(profile.credentialRef))
                    val credential = if (auth == AuthKind.Password) Credential(password, previous.privateKey, previous.passphrase)
                        else Credential(previous.password, privateKey.ifEmpty { previous.privateKey }, passphrase)
                    if (auth == AuthKind.PrivateKey) model.keys.publicKey(credential)
                    model.credentials.write(profile.credentialRef, credential)
                }
                model.update(model.local.value.copy(hosts = model.local.value.hosts.filter { it.id != id } + profile))
                dismiss()
            } catch (_: IllegalArgumentException) { error = t("host.check_required_fields") }
            catch (_: Exception) { error = t("app.secure_storage_save_failed") }
        }) { Text(t("common.save")) }
    }, dismissButton = { BorderedButton(dismiss) { Text(t("common.cancel")) } })
}

/** A name dialog's title, the name it starts from (a rename's current name) and its action. */
internal class NamePrompt(val title: String, val initial: String = "", val accept: (String) -> Unit)
@Composable internal fun NameDialog(title: String, accept: (String) -> Unit, dismiss: () -> Unit, initial: String = "") {
    // The current name starts selected: typing replaces it, moving the cursor edits it.
    var field by remember { mutableStateOf(initial.take(128).let { TextFieldValue(it, TextRange(0, it.length)) }) }
    val value = field.text
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, text = { OutlinedTextField(field, { field = it.copy(text = it.text.take(128)) }, label = { Text(t("common.name")) }, singleLine = true) },
        confirmButton = { BorderedButton({ accept(value) }, enabled = value.isNotBlank() && value.none { it == '.' || it == ':' || it.code < 32 }) { Text(t("common.ok")) } }, dismissButton = { BorderedButton(dismiss) { Text(t("common.cancel")) } })
}
@Composable internal fun ConfirmDialog(title: String, message: String, accept: () -> Unit, dismiss: () -> Unit) {
    AlertDialog(onDismissRequest = dismiss, title = { Text(title) }, text = { Text(message) }, confirmButton = { BorderedButton(accept) { Text(t("common.delete")) } }, dismissButton = { BorderedButton(dismiss) { Text(t("common.cancel")) } })
}

@Composable private fun EditorDialog(
    fullscreen: Boolean,
    onDismissRequest: () -> Unit,
    title: @Composable () -> Unit,
    text: @Composable () -> Unit,
    confirmButton: @Composable () -> Unit,
    dismissButton: @Composable () -> Unit = {},
) {
    if (!fullscreen) AlertDialog(onDismissRequest = onDismissRequest, title = title, text = text, confirmButton = confirmButton, dismissButton = dismissButton)
    else Dialog(onDismissRequest, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                ProvideTextStyle(MaterialTheme.typography.titleLarge) { title() }
                Box(Modifier.weight(1f).fillMaxWidth()) { text() }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) { dismissButton(); confirmButton() }
            }
        }
    }
}

@Composable internal fun FileActionLabel(text: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(text)
        if (text == t("files.open")) Text(" (experiment)", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
