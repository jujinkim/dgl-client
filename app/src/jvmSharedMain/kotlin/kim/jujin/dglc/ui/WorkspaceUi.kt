package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.layout
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*

@Composable private fun workspaceTitleCache(client: ClientConnection): SessionTitleCache {
    val localCache = remember(client) { SessionTitleCache() }
    return LocalAppModel.current?.connectionTitles(client) ?: localCache
}

@Composable internal fun workspaceTabTitle(client: ClientConnection, sessionOnly: Boolean = false): String {
    val session by client.session.collectAsState()
    val remote by client.remote.collectAsState()
    return workspaceTitleCache(client).title(remote, session, sessionOnly)
}

/** The tab's session name and its window·pane heading, which is empty when it adds nothing. */
@Composable internal fun workspaceTabParts(client: ClientConnection): Pair<String, String> {
    val session by client.session.collectAsState()
    val remote by client.remote.collectAsState()
    return workspaceTitleCache(client).parts(remote, session)
}

/** The current tab's accent frame, drawn over the edge of a tab or sidebar row. */
@Composable internal fun Modifier.currentFrame(current: Boolean): Modifier =
    if (current) border(2.dp, MaterialTheme.colorScheme.primary) else this

@Composable internal fun InfoBadge(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier.border(1.dp, MaterialTheme.colorScheme.outlineVariant, androidx.compose.foundation.shape.RoundedCornerShape(3.dp))
        .padding(horizontal = 4.dp, vertical = 1.dp),
        color = MaterialTheme.colorScheme.onSurfaceVariant, fontSize = 10.sp, lineHeight = 12.sp,
        maxLines = 1, overflow = TextOverflow.Ellipsis)
}

@OptIn(ExperimentalMaterial3Api::class)
/** A wide tab: the session name, then the host badge with the window·pane heading in small type. */
@Composable internal fun ConnectionTitle(client: ClientConnection, draggable: Boolean = false, dimmed: Boolean = false) {
    val (name, heading) = workspaceTabParts(client)
    val host = displayTreeText(client.host.alias)
    val full = listOf(host, name, heading).filter { it.isNotEmpty() }.joinToString(" · ")
    TooltipBox(positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
        tooltip = { PlainTooltip { Text(full) } }, state = rememberTooltipState(), enableUserInput = !draggable) {
        Column(Modifier.clearAndSetSemantics { contentDescription = full },
            horizontalAlignment = Alignment.Start) {
            // Tabs in the background fade so the selected one stands out.
            Text(compactTabTitle(name), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelLarge,
                color = if (dimmed) MaterialTheme.colorScheme.onSurfaceVariant else Color.Unspecified)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                InfoBadge(host, Modifier.widthIn(max = 120.dp))
                if (heading.isNotEmpty()) Text(compactTabTitle(heading), color = MaterialTheme.colorScheme.onSurfaceVariant,
                    fontSize = 11.sp, lineHeight = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable internal fun WorkspaceInputBlock(model: AppModel, owner: Any, blocked: Boolean) {
    SideEffect { model.blockInput(owner, blocked) }
    DisposableEffect(model, owner) { onDispose { model.blockInput(owner, false) } }
}

/** Title row shared by the wide sidebar's host and session sections so both read as peers. */
@Composable internal fun WorkspaceSectionHeader(title: String, leading: @Composable RowScope.() -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {}) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 12.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        leading()
        Text(title, Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.titleMedium,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
        actions()
    }
}

/**
 * The session tree under an expanded host row in the wide sidebar, indented on a tinted surface.
 * Its rows come from the host's tab, or from a tab-less probe; a closed probe's rows stay
 * read-only until refreshed, and still open their session as a tab.
 */
@Composable internal fun HostSessionTree(host: HostProfile, source: HostTreeSource?, preferences: Preferences, model: AppModel,
    opened: (ClientConnection) -> Unit = {},
    showAgents: (ClientConnection, String) -> Unit) {
    Column(Modifier.fillMaxWidth().padding(start = 12.dp).background(MaterialTheme.colorScheme.surfaceContainer)) {
        val presets = model.local.collectAsState().value.sessionPresets[host.id].orEmpty()
        if (source == null) {
            PresetRows(model, host, null, RemoteState(), presets)
            Text(t("workspace.connect_hint"), Modifier.padding(12.dp),
                color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
            return@Column
        }
        val client = source.client
        val live = source.live
        val status by client.status.collectAsState()
        val liveRemote by client.remote.collectAsState()
        val remote = if (live) liveRemote else source.probe?.cached ?: RemoteState()
        val session by client.session.collectAsState()
        val pane by client.pane.collectAsState()
        val refreshing by client.refreshing.collectAsState()
        val notices by model.agentNotifications.collectAsState()
        val selectedClient by model.selected.collectAsState()
        val expanded = remember(host.id) { mutableStateMapOf<String, Boolean>() }
        var prompt by remember(client) { mutableStateOf<NamePrompt?>(null) }
        var deletion by remember(client) { mutableStateOf<Pair<String, () -> Unit>?>(null) }
        val owner = remember { Any() }
        WorkspaceInputBlock(model, owner, prompt != null || deletion != null)
        val enabled = live && status.phase in setOf(Phase.Ready, Phase.Selecting, Phase.MissingSession)
        val generation = client.generation
        fun addSession() {
            prompt = NamePrompt(t("workspace.create_session")) { model.createSession(client, it) }
        }
        Row(Modifier.fillMaxWidth().padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(if (live) t("common.sessions") else t("workspace.list_paused"), Modifier.weight(1f),
                style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
            IconButton(::addSession, enabled = enabled,
                modifier = Modifier.semantics { contentDescription = t("workspace.create_session") }) { UiGlyph(UiIcons.plus) }
            IconButton({ model.refreshHost(host, client.takeIf { source.probe == null }) }, enabled = !live || !refreshing,
                modifier = Modifier.semantics { contentDescription = t("workspace.refresh_sessions") }) { UiGlyph(UiIcons.refresh) }
        }
        if (enabled && remote.sessions.isEmpty()) {
            Row(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = ::addSession)
                .heightIn(min = 48.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                UiGlyph(UiIcons.plus)
                Text(t("workspace.add_session"), maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        val treeRemote = remote.forPresetList(presets, enabled)
        treeRemote.hierarchyRows(preferences.showAllHierarchy).forEach { row -> key(row.key) {
            HierarchyEntry(row, 0, client, remote, session, pane, expanded, enabled, notices,
                { showAgents(client, it) }, { prompt = it }, { title, action -> deletion = title to action },
                { s, w, p ->
                    val target = if (live) model.openSession(client, s, w, p, generation) else model.openHostSession(host, s, w, p)
                    target?.let(opened)
                },
                selectable = enabled || !live, currentSession = session.takeIf { live && selectedClient === client })
        } }
        PresetRows(model, host, client.takeIf { live }, treeRemote, presets, enabled = status.phase != Phase.Shell)
        prompt?.let { p -> NameDialog(p.title, { if (client.generation == generation) p.accept(it); prompt = null }, { prompt = null }, p.initial) }
        deletion?.let { (title, action) -> ConfirmDialog(title, t("workspace.delete_remote_confirm"),
            { if (client.generation == generation) action(); deletion = null }, { deletion = null }) }
    }
}

private data class TabDrag(val tab: String, val position: Offset)

/** Flat keyed leaves keep composition identity independent of the shape of the split tree. */
@Composable internal fun WorkspaceContent(model: AppModel, preferences: Preferences, showAgents: (ClientConnection, String) -> Unit, openShortcutSettings: () -> Unit) {
    val workspace by model.workspace.collectAsState()
    val activeClient by model.selected.collectAsState()
    val blocks by model.inputBlocks.collectAsState()
    val filesShown by model.filesShown.collectAsState()
    val closeFiles = rememberFilesCloser(model)
    val focuses = remember(model) { java.util.IdentityHashMap<ClientConnection, TerminalFocus>() }
    val clients = model.connections.collectAsState().value
    SideEffect { focuses.keys.retainAll(clients.toSet()) }
    fun focus(client: ClientConnection) = focuses.getOrPut(client) { TerminalFocus() }
    LaunchedEffect(activeClient) { withFrameNanos { }; activeClient?.let { focus(it).request() } }
    Column(Modifier.fillMaxSize()) {
        WorkspaceGroups(workspace, model::changeWorkspace, "workspace.terminal_group", underlineTabs = true, visibleGroups = { ids ->
            // A tab showing its SFTP browser hides its terminal like a tab in the background.
            val shown = ids.mapNotNull { model.tabClient(workspace.groups[it]?.selected) }
                .filter { model.filesKey(it) !in filesShown }.toSet()
            val visibleClients = if (blocks.isEmpty()) shown else emptySet()
            SideEffect { model.visibleConnections = visibleClients }
            DisposableEffect(model) { onDispose { model.visibleConnections = emptySet() } }
        }, tabLabel = { tab ->
            model.tabClient(tab)?.let { displayTreeText(it.host.alias) + " · " + workspaceTabTitle(it) }
        }, tabContent = { tab, title, chosen ->
            model.tabClient(tab)?.let { client ->
                TextButton({ model.selectConnection(client) }, contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                    modifier = Modifier.widthIn(max = 220.dp).height(48.dp).semantics { contentDescription = title; selected = chosen }) {
                    ConnectionTitle(client, draggable = true, dimmed = !chosen)
                }
                filesTabBadge(model, client)?.let { InfoBadge(it) }
            }
        }, tabActions = { tab ->
            buildList {
                val client = model.tabClient(tab) ?: return@buildList
                if (model.fileTabs != null) {
                    val key = model.filesKey(client)
                    if (key in filesShown) add(t("files.terminal") to { model.showTerminal(key) })
                    else add(t("files.open") to { model.showFiles(client) })
                }
                add(t("workspace.close_tab") to { closeFiles(model.filesKey(client)) { model.removeConnection(client) } })
            }
        }) { groupId, group, groupOcclusion ->
            val client = model.tabClient(group.selected)
            if (client != null) key(client) {
                val browser = shownFiles(model, client)
                // Pressing anywhere in the browser makes its tab the current one, as a terminal tap does.
                if (browser != null) Box(Modifier.fillMaxSize().pointerInput(client) {
                    awaitEachGesture {
                        awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                        if (!model.inputBlocked()) model.selectConnection(client)
                    }
                }) { TabFilePanel(model, browser, back = false) }
                else {
                    val terminalFocus = focus(client)
                    terminalFocus.activate = { if (!model.inputBlocked()) model.selectConnection(client) }
                    CompositionLocalProvider(LocalTerminalOcclusion provides groupOcclusion) {
                        ConnectionScreen(client, preferences, model, { showAgents(client, it) }, workspace = true, sharedFocus = terminalFocus) {
                            model.selected.value === client
                        }
                    }
                }
            } else Box(Modifier.fillMaxSize().clickable { model.changeWorkspace { it.activate(groupId) } }, contentAlignment = Alignment.Center) {
                Text(t("workspace.drop_hint"), Modifier.padding(16.dp))
            }
        }
        // Terminal keys and pane tools only act on a shown terminal.
        activeClient?.let { client -> key(client) {
            if (shownFiles(model, client) == null) WorkspaceInputTools(client, model, preferences, focus(client), openShortcutSettings)
        } }
    }
}

/** Both workspaces share the same drag targets, size limits, divider and IME projection. */
@Composable internal fun ColumnScope.WorkspaceGroups(
    workspace: WorkspaceState,
    change: ((WorkspaceState) -> WorkspaceState) -> Unit,
    groupLabel: String,
    visibleGroups: @Composable (Set<String>) -> Unit,
    tabLabel: @Composable (String) -> String?,
    tabContent: @Composable RowScope.(String, String, Boolean) -> Unit,
    tabActions: (String) -> List<Pair<String, () -> Unit>>,
    underlineTabs: Boolean = false,
    content: @Composable BoxScope.(String, WorkspaceGroup, WindowInsets) -> Unit,
) {
    var drag by remember { mutableStateOf<TabDrag?>(null) }
    var preview by remember { mutableStateOf<WorkspaceState?>(null) }
    val tabBounds = remember { mutableMapOf<String, Rect>() }
    SideEffect { tabBounds.keys.retainAll(workspace.groups.values.flatMap { it.tabs }.toSet()) }
    val localDensity = LocalDensity.current
    val density = localDensity.density
    val occlusion = LocalTerminalOcclusion.current
    Column(Modifier.weight(1f).fillMaxWidth().onPreviewKeyEvent {
        if (it.type == KeyEventType.KeyDown && it.key == Key.Escape && (drag != null || preview != null)) {
            drag = null; preview = null; true
        } else false
    }) {
        // Subcompose only for real window changes. IME compression happens in leaf layout.
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth().clipToBounds().layout { measurable, constraints ->
            val logical = constraints.maxHeight + occlusion.getBottom(this)
            val child = measurable.measure(constraints.copy(minHeight = logical, maxHeight = logical))
            layout(child.width, constraints.maxHeight) { child.place(0, 0) }
        }.semantics { contentDescription = t("workspace.split_workspace") }) {
            val width = maxWidth.value; val height = maxHeight.value
            val logicalHeight = height
            var origin by remember { mutableStateOf(Offset.Zero) }
            val layout = preview?.takeIf { it.groups == workspace.groups } ?: workspace
            // Read in composition only while dragging, never for each IME frame.
            fun visibleProjection() = layout.project(width, logicalHeight,
                (height - occlusion.getBottom(localDensity) / density).coerceAtLeast(0f))
            val projection = layout.project(width, logicalHeight, logicalHeight)
            val fits = projection.fits
            val rects = projection.visible
            visibleGroups(rects.keys)
            val candidate = drag?.let { moving ->
                val point = (moving.position - origin) / density
                visibleProjection().visible.entries.firstOrNull { it.value.contains(point.x, point.y) }?.let { (id, rect) ->
                    val local = point - Offset(rect.x, rect.y)
                    val edge = when {
                        local.y < 48f -> DropEdge.Center
                        local.x < minOf(56f, rect.width / 4) -> DropEdge.Left
                        local.x > rect.width - minOf(56f, rect.width / 4) -> DropEdge.Right
                        local.y < minOf(80f, rect.height / 4) -> DropEdge.Top
                        local.y > rect.height - minOf(56f, rect.height / 4) -> DropEdge.Bottom
                        else -> DropEdge.Center
                    }
                    val index = workspace.groups.getValue(id).tabs.filter { it != moving.tab }.indexOfFirst {
                        tabBounds[it]?.let { bounds -> moving.position.x < bounds.center.x } == true
                    }.takeIf { it >= 0 } ?: Int.MAX_VALUE
                    WorkspaceDrop(id, edge, index).takeIf { workspace.canDrop(moving.tab, it, width, logicalHeight) && (fits || it.edge == DropEdge.Center) }
                }
            }
            val currentCandidate by rememberUpdatedState(candidate)
            val currentDrag by rememberUpdatedState(drag)
            Box(Modifier.fillMaxSize().onGloballyPositioned { origin = it.boundsInRoot().topLeft }) {
                rects.forEach { (groupId, rect) -> key(groupId) {
                    val group = workspace.groups.getValue(groupId)
                    val active = workspace.activeGroup == groupId
                    val groupOcclusion = remember(layout, width, logicalHeight, groupId, occlusion, density) {
                        object : WindowInsets {
                            override fun getLeft(density: Density, layoutDirection: LayoutDirection) = 0
                            override fun getRight(density: Density, layoutDirection: LayoutDirection) = 0
                            override fun getTop(density: Density) = 0
                            override fun getBottom(density: Density): Int {
                                val visible = visibleProjection().visible.getValue(groupId)
                                return (with(density) { rect.height.dp.roundToPx() } -
                                    with(density) { visible.height.dp.roundToPx() }).coerceAtLeast(0)
                            }
                        }
                    }
                    Column(Modifier.layout { measurable, _ ->
                        val visible = visibleProjection().visible.getValue(groupId)
                        val child = measurable.measure(Constraints.fixed(visible.width.dp.roundToPx(), visible.height.dp.roundToPx()))
                        layout(child.width, child.height) { child.place(visible.x.dp.roundToPx(), visible.y.dp.roundToPx()) }
                    }
                        .clipToBounds()
                        .then(if (underlineTabs && workspace.groups.size == 1) Modifier else
                            Modifier.border(if (active && !underlineTabs) 2.dp else 1.dp,
                                if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant))
                        .semantics { contentDescription = tr(groupLabel, workspace.root.leaves().indexOfFirst { it.id == groupId } + 1); selected = active }) {
                        Row(Modifier.fillMaxWidth().height(48.dp).background(MaterialTheme.colorScheme.surfaceContainer), verticalAlignment = Alignment.CenterVertically) {
                            Row(Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                                group.tabs.forEach { tab -> key(tab) { tabLabel(tab)?.let { title ->
                                    var bounds by remember { mutableStateOf(Rect.Zero) }
                                    // Selecting from the session panel scrolls an off-screen tab into the strip.
                                    val reveal = remember { BringIntoViewRequester() }
                                    LaunchedEffect(group.selected == tab) { if (group.selected == tab) reveal.bringIntoView() }
                                    Row(Modifier.bringIntoViewRequester(reveal).onGloballyPositioned { bounds = it.boundsInRoot(); tabBounds[tab] = bounds }
                                        .then(if (underlineTabs) Modifier.activeTab(group.selected == tab, MaterialTheme.colorScheme.primary)
                                            else Modifier.background(if (group.selected == tab) MaterialTheme.colorScheme.secondaryContainer
                                                else MaterialTheme.colorScheme.surfaceContainer).currentFrame(active && group.selected == tab))
                                        .workspaceTabDrag(tab, { bounds.topLeft }, { drag = TabDrag(tab, it) }, { drag = drag?.copy(position = it) }, {
                                            val moving = currentDrag; val target = currentCandidate
                                            if (moving != null && target != null) change { it.drop(moving.tab, target, width, logicalHeight) }
                                            drag = null
                                        }, { drag = null }), verticalAlignment = Alignment.CenterVertically) {
                                        tabContent(tab, title, group.selected == tab)
                                        TreeMenu(tr("workspace.tab_menu", title), buildList {
                                            addAll(tabActions(tab))
                                            val index = group.tabs.indexOf(tab)
                                            if (index > 0) add(t("workspace.move_tab_earlier") to { change { it.move(tab, groupId, index - 1) } })
                                            if (index < group.tabs.lastIndex) add(t("workspace.move_tab_later") to { change { it.move(tab, groupId, index + 1) } })
                                            workspace.root.leaves().filter { it.id != groupId }.forEach { leaf ->
                                                add(tr("workspace.move_to_group", workspace.root.leaves().indexOf(leaf) + 1) to { change { it.move(tab, leaf.id) } })
                                            }
                                        })
                                    }
                                } } }
                            }
                            listOf(SplitAxis.Horizontal to t("workspace.split_app_left_right"), SplitAxis.Vertical to t("workspace.split_app_top_bottom")).forEach { (axis, label) ->
                                IconButton({ change { it.split(groupId, axis, width, logicalHeight) } },
                                    enabled = workspace.split(groupId, axis, width, logicalHeight) != workspace,
                                    modifier = Modifier.size(48.dp).semantics { contentDescription = label }) {
                                    UiGlyph(if (axis == SplitAxis.Horizontal) UiIcons.splitHorizontal else UiIcons.splitVertical)
                                }
                            }
                            TreeMenu(t("workspace.app_split_menu"), buildList {
                                if (workspace.groups.size > 1) add(t("workspace.merge_adjacent") to { change { it.merge(groupId) } })
                            }, enabled = workspace.groups.size > 1)
                        }
                        Box(Modifier.weight(1f).fillMaxWidth()) {
                            content(groupId, group, groupOcclusion)
                        }
                    }
                } }
                if (fits) layout.root.nodeRectangles(width, height).forEach { (id, rect) ->
                    val split = findWorkspaceSplit(layout.root, id) ?: return@forEach
                    val horizontal = split.axis == SplitAxis.Horizontal
                    var original: WorkspaceState? = null
                    var delta = 0f
                    Box(Modifier.layout { measurable, _ ->
                        val visibleHeight = (height - occlusion.getBottom(this) / density).coerceAtLeast(0f)
                        val visibleRects = layout.root.nodeRectangles(width, visibleHeight)
                        val visibleRect = visibleRects.getValue(id)
                        val first = visibleRects.getValue(split.first.id)
                        val vx = if (horizontal) first.x + first.width + WorkspaceState.DIVIDER / 2 - 24 else visibleRect.x
                        val vy = if (horizontal) visibleRect.y else first.y + first.height + WorkspaceState.DIVIDER / 2 - 24
                        val child = measurable.measure(Constraints.fixed(
                            (if (horizontal) 48.dp else visibleRect.width.dp).roundToPx(),
                            (if (horizontal) visibleRect.height.dp else 48.dp).roundToPx()))
                        layout(child.width, child.height) { child.place(vx.dp.roundToPx(), vy.dp.roundToPx()) }
                    }
                        .semantics { contentDescription = t("workspace.resize_split_boundary") }
                        .pointerInput(id, width, height, workspace.root) {
                            detectDragGestures(onDragStart = { original = workspace; delta = 0f }, onDragCancel = { preview = null },
                                onDragEnd = { preview?.let { value -> change {
                                    if (it.root == original?.root) it.copy(root = value.root) else it
                                } }; preview = null }) { change, amount ->
                                change.consume(); delta += (if (horizontal) amount.x else amount.y) / density
                                val extent = (if (horizontal) rect.width else rect.height) - WorkspaceState.DIVIDER
                                preview = original?.resize(id, split.ratio + delta / extent, width, logicalHeight)
                            }
                        }, contentAlignment = Alignment.Center) {
                        Box((if (horizontal) Modifier.width(WorkspaceState.DIVIDER.dp).fillMaxHeight() else Modifier.height(WorkspaceState.DIVIDER.dp).fillMaxWidth())
                            .background(MaterialTheme.colorScheme.outlineVariant))
                    }
                }
                candidate?.let { target -> rects[target.group]?.let { rect ->
                    val p = when (target.edge) {
                        DropEdge.Left -> rect.copy(width = rect.width / 2)
                        DropEdge.Right -> rect.copy(x = rect.x + rect.width / 2, width = rect.width / 2)
                        DropEdge.Top -> rect.copy(height = rect.height / 2)
                        DropEdge.Bottom -> rect.copy(y = rect.y + rect.height / 2, height = rect.height / 2)
                        DropEdge.Center -> rect
                    }
                    Box(Modifier.offset { IntOffset((p.x * density).toInt(), (p.y * density).toInt()) }.size(p.width.dp, p.height.dp)
                        .background(MaterialTheme.colorScheme.primary.copy(alpha = .18f)).border(2.dp, MaterialTheme.colorScheme.primary)
                        .semantics { contentDescription = t("workspace.tab_placement_preview") })
                } }
            }
        }
    }
}

@Composable private fun WorkspaceInputTools(client: ClientConnection, model: AppModel, preferences: Preferences, focus: TerminalFocus, openShortcutSettings: () -> Unit) {
    val composer = remember(client) { model.composer(client) }
    val opened by composer.opened.collectAsState()
    val status by client.status.collectAsState()
    val blocks by model.inputBlocks.collectAsState()
    val owner = remember { Any() }
    val deleteOwner = remember { Any() }
    var deleting by remember { mutableStateOf<String?>(null) }
    WorkspaceInputBlock(model, owner, opened)
    WorkspaceInputBlock(model, deleteOwner, deleting != null)
    val allowed = { blocks.isEmpty() && model.selected.value === client && !model.inputBlocked() }
    PlatformInputRegistration(client, preferences, allowed)
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(t("pane.tools"), Modifier.weight(1f).padding(start = 8.dp), style = MaterialTheme.typography.labelSmall)
        PaneToolbarToggle(preferences.mobilePaneToolbarVisible) {
            model.modify { it.copy(preferences = it.preferences.copy(mobilePaneToolbarVisible = !it.preferences.mobilePaneToolbarVisible)) }
        }
    }
    if (preferences.mobilePaneToolbarVisible) TmuxPaneToolbar(client, { focus.request() }) { deleting = it }
    TerminalShortcutBar(client, preferences, { model.selected.value === client }, focus, mobile = true,
        openComposer = composer::open, workspace = true, mobileShortcutBarTwoRows = preferences.mobileShortcutBarTwoRows,
        keyboardAlwaysVisible = preferences.androidKeyboardAlwaysVisible, inputGate = model, openShortcutSettings = openShortcutSettings)
    if (opened) {
        DisposableEffect(composer) { onDispose { model.blockInput(owner, false); if (model.selected.value === client) focus.request() } }
        TextInputDialog(composer, focus, { model.selected.value === client && !model.inputBlocked(owner) }, status.acceptsInput,
            composerSession(client, composer))
    }
    deleting?.let { pane -> ConfirmDialog(t("pane.close_current"), t("workspace.delete_remote_confirm"),
        { client.manage(TmuxCommand.killPane(pane)); deleting = null }, { deleting = null }) }
}

private fun findWorkspaceSplit(node: WorkspaceNode, id: String): WorkspaceNode.Split? = when (node) {
    is WorkspaceNode.Leaf -> null
    is WorkspaceNode.Split -> if (node.id == id) node else findWorkspaceSplit(node.first, id) ?: findWorkspaceSplit(node.second, id)
}

@Composable private fun Modifier.workspaceTabDrag(tab: String, origin: () -> Offset, start: (Offset) -> Unit, move: (Offset) -> Unit,
    end: () -> Unit, cancel: () -> Unit): Modifier {
    val latestOrigin by rememberUpdatedState(origin)
    val latestStart by rememberUpdatedState(start)
    val latestMove by rememberUpdatedState(move)
    val latestEnd by rememberUpdatedState(end)
    val latestCancel by rememberUpdatedState(cancel)
    return pointerInput(tab) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        val begun = if (down.type == PointerType.Mouse) awaitTouchSlopOrCancellation(down.id) { change, _ -> change.consume() }
            else awaitLongPressOrCancellation(down.id)
        if (begun != null) {
            latestStart(latestOrigin() + begun.position)
            try {
                val finished = drag(begun.id) { change -> latestMove(latestOrigin() + change.position); change.consume() }
                if (finished) latestEnd() else latestCancel()
            } catch (cancelled: kotlinx.coroutines.CancellationException) { latestCancel(); throw cancelled }
        }
    }
    }
}
