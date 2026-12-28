package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.platform.ViewConfiguration
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.*
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kotlinx.coroutines.flow.first

/** Capture before opening a focusable popup; restore after its window is removed. */
@Composable internal expect fun rememberAppFocusCapture(): () -> (() -> Unit)
internal expect fun imePreservingPopupProperties(): PopupProperties

/** Reserve a terminal strip below the scrollable header, even with expanded pane tools. */
internal fun mobileHeaderLimit(height: Int, bottom: Int, terminalMinimum: Int) =
    (height - bottom - terminalMinimum).coerceAtLeast(0)

internal fun mobileTerminalHeight(height: Int, bottom: Int, header: Int, terminalMinimum: Int): Int {
    val visibleHeader = minOf(header, mobileHeaderLimit(height, bottom, terminalMinimum))
    return (height - bottom - visibleHeader).coerceAtLeast(0)
}

@Composable internal fun MobileTerminalLayout(header: @Composable () -> Unit, terminal: @Composable () -> Unit,
    tabs: @Composable () -> Unit, tools: @Composable () -> Unit) {
    val scroll = rememberScrollState()
    val ime = LocalTerminalOcclusion.current
    val occlusion = remember {
        object : WindowInsets by WindowInsets(0) {
            var hidden by mutableIntStateOf(0)
            override fun getBottom(density: Density) = hidden
        }
    }
    Layout(modifier = Modifier.fillMaxSize().clipToBounds(), content = {
        Column(Modifier.fillMaxWidth().verticalScroll(scroll)) { header() }
        Box(Modifier.fillMaxSize()) {
            CompositionLocalProvider(LocalTerminalOcclusion provides occlusion) { terminal() }
        }
        Box { tabs() }
        Box { tools() }
    }) { children, constraints ->
        val width = constraints.maxWidth
        val height = constraints.maxHeight
        val row = Constraints.fixedWidth(width)
        val bar = children[3].measure(row)
        val strip = children[2].measure(row)
        val bottom = bar.height + strip.height
        val minimum = 48.dp.roundToPx()
        val top = children[0].measure(row.copy(maxHeight = mobileHeaderLimit(height, bottom, minimum)))
        // Scroll range is updated during measurement. Account for the header space reclaimed
        // by scrolling so that IME animation cannot resize the remote grid in pan mode.
        val fullHeader = top.height + scroll.maxValue
        val visible = (height - bottom - top.height).coerceAtLeast(0)
        val logical = mobileTerminalHeight(height + ime.getBottom(this), bottom, fullHeader, minimum)
        occlusion.hidden = logical - visible
        val screen = children[1].measure(Constraints.fixed(width, visible))
        layout(width, height) {
            top.place(0, 0)
            screen.place(0, top.height)
            strip.place(0, height - bottom)
            bar.place(0, height - bar.height)
        }
    }
}

@Composable internal fun MobileHeader(hostName: String?, showingHosts: Boolean, toggleHosts: () -> Unit, openTmux: () -> Unit,
    menu: @Composable () -> Unit, notification: @Composable () -> Unit, hostActions: @Composable RowScope.() -> Unit) {
    val colors = MaterialTheme.colorScheme
    Column(Modifier.fillMaxWidth().background(colors.surface)) {
        Row(Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            MobileAppIcon()
            Spacer(Modifier.width(4.dp))
            IconButton(toggleHosts, enabled = hostName != null, modifier = Modifier.size(48.dp)
                .semantics { contentDescription = t(if (showingHosts) "common.terminal" else "common.hosts") }) {
                Icon(if (showingHosts) UiIcons.terminal else UiIcons.hosts, null, Modifier.size(20.dp))
            }
            Spacer(Modifier.weight(1f))
            menu()
            notification()
        }
        Row(Modifier.fillMaxWidth().height(48.dp).padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text(buildAnnotatedString {
                    withStyle(SpanStyle(color = colors.onSurfaceVariant, fontSize = 12.sp)) { append(tr("mobile.current_host", "")) }
                    withStyle(SpanStyle(fontWeight = FontWeight.Medium)) { append(hostName?.let(::displayTreeText) ?: "—") }
                }, Modifier.weight(1f).padding(end = 8.dp), style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                hostActions()
            }
            BorderedButton(openTmux, enabled = hostName != null, modifier = Modifier
                .semantics { contentDescription = t("mobile.manage_tmux") }, contentPadding = PaddingValues(horizontal = 10.dp)) {
                Text("tmux", style = MaterialTheme.typography.labelMedium, modifier = Modifier.clearAndSetSemantics {})
                Spacer(Modifier.width(4.dp))
                Icon(UiIcons.chevronDown, null, Modifier.size(14.dp))
            }
        }
        HorizontalDivider()
    }
}

@Composable internal fun MobileHeaderMenu(label: String, actions: List<Pair<String, () -> Unit>>) {
    var expanded by remember { mutableStateOf(false) }
    val model = LocalAppModel.current
    val owner = remember { Any() }
    if (model != null) WorkspaceInputBlock(model, owner, expanded)
    fun dismiss() { expanded = false; model?.blockInput(owner, false) }
    Box(Modifier.size(48.dp)) {
        IconButton({ expanded = true }, modifier = Modifier.size(48.dp).semantics { contentDescription = label }) {
            Icon(UiIcons.more, null, Modifier.size(20.dp))
        }
        DropdownMenu(expanded, ::dismiss, shadowElevation = 0.dp, tonalElevation = 0.dp,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
            actions.forEachIndexed { index, (text, action) ->
                if (index > 0 && index == actions.lastIndex) HorizontalDivider()
                DropdownMenuItem(text = { FileActionLabel(text) }, onClick = { dismiss(); action() })
            }
        }
    }
}

@Composable internal fun MobileConnectionTabs(connections: List<ClientConnection>, selected: ClientConnection?, state: LazyListState,
    select: (ClientConnection) -> Unit, close: (ClientConnection) -> Unit) {
    val model = LocalAppModel.current
    var viewportWidth by remember { mutableIntStateOf(0) }
    val viewConfiguration = LocalViewConfiguration.current
    val compactConfiguration = remember(viewConfiguration) { object : ViewConfiguration by viewConfiguration {
        override val minimumTouchTargetSize = DpSize(30.dp, 30.dp)
    } }
    LaunchedEffect(selected, connections, viewportWidth) {
        val index = connections.indexOf(selected)
        if (index >= 0) {
            // Wait for additions to be measured before deciding whether the whole tab is visible.
            snapshotFlow { state.layoutInfo.totalItemsCount }.first { it == connections.size }
            val layout = state.layoutInfo
            val item = layout.visibleItemsInfo.firstOrNull { it.index == index }
            if (item == null || item.offset < layout.viewportStartOffset || item.offset + item.size > layout.viewportEndOffset) {
                state.animateScrollToItem(index)
            }
        }
    }
    CompositionLocalProvider(LocalViewConfiguration provides compactConfiguration) {
    LazyRow(state = state, modifier = Modifier.fillMaxWidth().height(36.dp).onSizeChanged { viewportWidth = it.width }
        .semantics { contentDescription = t("mobile.open_connection_tabs") }, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        // Workspace IDs are Bundle-safe and remain stable across duplicate hosts and tab switches.
        // The positional fallback covers the first frame before App reconciles new connections.
        items(connections, key = { model?.tabId(it) ?: connections.indexOf(it) }) { client ->
            val title = "${displayTreeText(client.host.alias)} · ${workspaceTabTitle(client, sessionOnly = true)}"
            val active = client === selected
            Row(Modifier.widthIn(min = 112.dp, max = 240.dp).width(IntrinsicSize.Max).fillMaxHeight()
                .background(if (active) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceVariant)
                .selectable(active, role = Role.Tab, onClick = { select(client) })
                .semantics { contentDescription = title }.padding(start = 8.dp, end = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(title, Modifier.weight(1f).clearAndSetSemantics {}, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (active) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurface)
                model?.let { filesTabBadge(it, client) }?.let { InfoBadge(it, Modifier.padding(start = 4.dp)) }
                Box(Modifier.size(30.dp).clickable(role = Role.Button, onClick = { close(client) })
                    .semantics { contentDescription = tr("common.close_named", title) }, contentAlignment = Alignment.Center) {
                    UiGlyph(UiIcons.close, Modifier.clearAndSetSemantics {})
                }
            }
        }
    }
    }
}

internal enum class NotificationList(val title: String) {
    General("notification.general"), Session("notification.session")
}

@Composable internal fun issueColor(severity: IssueSeverity): Color = when {
    severity == IssueSeverity.Warning -> MaterialTheme.colorScheme.error
    MaterialTheme.colorScheme.surface.luminance() < 0.5f -> Color(0xffe9ba64)
    else -> Color(0xff805400)
}

@Composable internal fun NotificationTime(at: Long) {
    val now by produceState(System.currentTimeMillis(), at) {
        while (true) {
            val time = System.currentTimeMillis()
            value = time
            val elapsed = (time - at).coerceAtLeast(0)
            val unit = when {
                elapsed < 60_000 -> 1_000L
                elapsed < 3_600_000 -> 60_000L
                else -> break
            }
            kotlinx.coroutines.delay(unit - elapsed % unit)
        }
    }
    val seconds = (now - at).coerceAtLeast(0) / 1000
    val label = when {
        seconds < 60 -> tr("notification.seconds_ago", seconds)
        seconds < 3600 -> tr("notification.minutes_ago", seconds / 60)
        else -> java.text.DateFormat.getTimeInstance(java.text.DateFormat.SHORT).format(java.util.Date(at))
    }
    Text(label, style = MaterialTheme.typography.labelSmall)
}

@Composable internal fun GeneralNoticeRow(notice: GeneralNotice) {
    Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(t(if (notice.severity == IssueSeverity.Caution) "notification.caution" else "notification.warning"),
                color = issueColor(notice.severity), style = MaterialTheme.typography.labelMedium)
            NotificationTime(notice.at)
        }
        Text(notice.message, style = MaterialTheme.typography.bodyMedium)
        Text(displayTreeText(notice.host), style = MaterialTheme.typography.labelSmall)
    }
}

@Composable internal fun MobileNotificationButton(list: NotificationList, unread: Int, open: () -> Unit, popup: @Composable (Rect) -> Unit) {
    var anchor by remember { mutableStateOf(Rect.Zero) }
    Box(Modifier.onGloballyPositioned { anchor = it.boundsInWindow() }) {
        IconButton(open, modifier = Modifier.size(48.dp).semantics { contentDescription = "${t(list.title)} $unread" }) {
            Box(Modifier.size(20.dp)) {
                Icon(if (list == NotificationList.General) UiIcons.bell else UiIcons.response, null, Modifier.fillMaxSize())
                if (unread > 0) Box(Modifier.align(Alignment.TopEnd).size(6.dp)
                    .background(MaterialTheme.colorScheme.primary, androidx.compose.foundation.shape.CircleShape))
            }
        }
        popup(anchor)
    }
}

internal class NotificationPopupPosition(private val available: IntRect, private val margin: Int) : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize): IntOffset {
        val left = maxOf(margin, available.left + margin)
        val right = minOf(windowSize.width - margin, available.right - margin)
        val bottom = minOf(windowSize.height - margin, available.bottom - margin)
        return IntOffset((anchorBounds.right - popupContentSize.width).coerceIn(left, maxOf(left, right - popupContentSize.width)),
            anchorBounds.bottom.coerceAtMost(maxOf(available.top + margin, bottom - popupContentSize.height)))
    }
}

@Composable internal fun MobileNotifications(list: NotificationList, model: AppModel, availableBounds: Rect, anchor: Rect, restoreFocus: () -> Unit, dismiss: () -> Unit) {
    val notices by model.agentNotifications.collectAsState()
    val issues by model.generalNotifications.recent.collectAsState()
    val general = list == NotificationList.General
    val density = LocalDensity.current
    if (anchor == Rect.Zero || availableBounds == Rect.Zero) return
    val margin = with(density) { 8.dp.roundToPx() }
    val bounds = IntRect(availableBounds.left.toInt(), availableBounds.top.toInt(), availableBounds.right.toInt(), availableBounds.bottom.toInt())
    val width = with(density) { (availableBounds.width - 2 * margin).coerceAtLeast(0f).toDp() }.coerceAtMost(360.dp)
    val height = with(density) { (availableBounds.bottom - anchor.bottom - margin).coerceAtLeast(0f).toDp() }.coerceAtMost(480.dp)
    DisposableEffect(Unit) { onDispose { restoreFocus() } }
    Popup(popupPositionProvider = remember(bounds, margin) { NotificationPopupPosition(bounds, margin) }, onDismissRequest = dismiss,
        properties = imePreservingPopupProperties()) {
        Surface(Modifier.width(width).heightIn(max = height).semantics { paneTitle = t(list.title) }, shadowElevation = 8.dp,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
            Column {
                Row(Modifier.fillMaxWidth().padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(if (general) t(list.title) else tr("agent.recent_notifications_unread", notices.count { !it.read }), Modifier.weight(1f),
                        style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    BorderedButton(dismiss) { Text(t("common.close")) }
                }
                HorizontalDivider()
                androidx.compose.foundation.lazy.LazyColumn(Modifier.weight(1f, fill = false)) {
                    if (general) {
                        if (issues.isEmpty()) item { Text(t("agent.no_notifications_received"), Modifier.padding(12.dp)) }
                        items(issues, key = { it.id }) { notice -> GeneralNoticeRow(notice); HorizontalDivider() }
                    } else {
                        if (notices.isEmpty()) item { Text(t("agent.no_notifications_received"), Modifier.padding(12.dp)) }
                        items(notices, key = { it.id }) { notice ->
                            Column(Modifier.fillMaxWidth().clickable { model.openAgentNotice(notice.id); dismiss() }
                                .semantics(mergeDescendants = true) { stateDescription = t(if (notice.read) "common.read" else "common.unread") }
                                .padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                    Text(agentName(notice.event.agent), style = MaterialTheme.typography.titleSmall)
                                    Text(t(if (notice.read) "common.read" else "common.unread"), style = MaterialTheme.typography.labelSmall)
                                }
                                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                    UiGlyph(agentIcon(notice.event.kind))
                                    Text(agentMessage(notice.event.kind), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                                }
                                Text(notice.chatPlace(model.local.value.hosts)?.let { "$it · ${displayTreeText(notice.chat?.name.orEmpty())}" }
                                    ?: displayTreeText(model.connections.value.firstOrNull { it.agentEndpoint == notice.endpoint }?.host?.alias ?: notice.endpoint),
                                    style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                NotificationTime(notice.event.at)
                            }
                            HorizontalDivider()
                        }
                    }
                }
            }
        }
    }
}
