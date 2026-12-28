package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.AppModel
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.VibeScreen.*

private data class Destination(val screen: VibeScreen, val label: String, val icon: ImageVector)
private val home = Destination(Home, "vibe.home", UiIcons.home)
private val projects = Destination(Projects, "vibe.projects", UiIcons.projects)
private val settings = Destination(Settings, "vibe.setup", UiIcons.sliders)
private val tasks = Destination(Tasks, "vibe.tasks", UiIcons.tasks)
private val files = Destination(Files, "vibe.files", UiIcons.folder)
private val changesTool = Destination(Changes, "vibe.diff", UiIcons.changes)
private val chatTool = Destination(Chat, "vibe.chat", UiIcons.response)
private val terminal = Destination(Terminal, "vibe.shell", UiIcons.terminal)
private val usage = Destination(Usage, "vibe.usage", UiIcons.usage)
private val logs = Destination(Logs, "vibe.logs", UiIcons.history)
private val primary = listOf(chatTool, files, changesTool, terminal)
internal val phoneLabels get() = primary.map { it.label } + "common.more"

@Composable private fun NavItem(
    label: String, icon: ImageVector, active: Boolean, showLabel: Boolean, modifier: Modifier,
    menu: Boolean = false, click: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val foreground = if (active) colors.primary else colors.onSurface
    Column(modifier.heightIn(min = VibeTarget)
        .background(if (active) colors.secondaryContainer else Color.Transparent)
        .semantics {
            if (!menu) selected = active
            if (!showLabel) contentDescription = label
        }
        .clickable(role = if (menu) Role.Button else Role.Tab, onClick = click),
        verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
        Icon(icon, null, Modifier.size(20.dp), tint = foreground)
        if (showLabel) Text(label, color = foreground, fontSize = 12.sp, lineHeight = 16.sp,
            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable internal fun VibeMemory.Navigation(width: Dp, compact: Boolean, manual: () -> Unit) {
    val medium = width >= 600.dp
    val labels = !compact && width / 5 >= 52.dp * LocalDensity.current.fontScale
    var menu by remember(screen) { mutableStateOf(false) }
    fun open(to: VibeScreen) {
        menu = false
        when {
            to == Home || to == Settings || to == Projects -> go(to)
            to == Usage -> showUsage()
            project == null || onHome -> go(Projects)
            to == Files && screen == Chat && current != null -> go(Code, tab = true)
            else -> showScreen(to, tab = true)
        }
    }
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer),
        verticalAlignment = Alignment.CenterVertically) {
        for (page in primary) {
            val active = page.screen == screen || page.screen == Files && screen == Code ||
                page.screen == Changes && screen == Diff
            NavItem(t(page.label), page.icon, active, labels, Modifier.weight(1f)) { open(page.screen) }
        }
        if (medium) NavItem(t(projects.label), projects.icon, popup == Projects, labels, Modifier.weight(1f)) { open(Projects) }
        Box(Modifier.weight(1f)) {
            NavItem(t("common.more"), UiIcons.more, menu, labels, Modifier.fillMaxWidth(), menu = true) { menu = true }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                for (page in listOf(projects, tasks, usage, logs, settings, home)) {
                    DropdownMenuItem(text = { Text(t(page.label)) }, leadingIcon = { UiGlyph(page.icon) },
                        onClick = { open(page.screen) })
                }
                DropdownMenuItem(text = { Text(t("vibe.manual")) }, onClick = { menu = false; manual() })
            }
        }
    }
}

@Composable internal fun VibeMemory.Rail(layout: VibeLayout, left: Boolean) {
    val focus = LocalFocusManager.current
    Column(Modifier.width(VibeTarget).fillMaxHeight().background(MaterialTheme.colorScheme.surfaceContainer)
        .verticalScroll(rememberScrollState())) {
        for (page in if (left) listOf(files, projects, changesTool, home) else listOf(chatTool,tasks,usage)) {
            val active = when (page.screen) {
                Home -> onHome
                else -> (if (left) layout.left else layout.right) == page.screen
            }
            VIcon(page.icon, t(page.label), active) {
                focus.clearFocus()
                when {
                    page.screen == Home -> go(Home)
                    page.screen == Projects -> docks.explore(Projects,layout.left)
                    project == null || onHome -> go(Projects)
                    left -> {
                        docks.explore(page.screen,layout.left)
                        if (page.screen == Changes && !docks.hideExplorer) loadChanges()
                    }
                    screen == page.screen -> docks.close(Dock.Right)
                    else -> docks.inspect(page.screen,layout.right,tabs.multiple)
                }
            }
        }
        if (!left) VIcon(settings.icon, t(settings.label)) { go(Settings) }
    }
}

@Composable internal fun VibeMemory.ToolHeader(dock: Dock, tool: VibeScreen) {
    val title = when (tool) {
        Projects -> "vibe.projects"
        Files -> "vibe.files"
        Changes -> "vibe.diff"
        Tasks -> "vibe.tasks"
        Usage -> "vibe.usage"
        else -> "vibe.chat"
    }
    Row(Modifier.fillMaxWidth().height(VibeTarget).background(MaterialTheme.colorScheme.surfaceContainer)
        .padding(start = VibeInset), verticalAlignment = Alignment.CenterVertically) {
        Text(t(title), Modifier.weight(1f), fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
        if (tool == Usage) VIcon(UiIcons.refresh, t("vibe.refresh")) { refreshUsage(host) }
        DockButtons(dock)
    }
}

@Composable internal fun VibeMemory.DockButtons(dock: Dock) {
    val full = docks.maximized == dock
    VIcon(if (full) UiIcons.restore else UiIcons.expand, t(if (full) "vibe.restore" else "vibe.expand")) { docks.maximize(dock) }
    VIcon(UiIcons.close, t("vibe.close_panel")) { docks.close(dock) }
}

@Composable internal fun VibeMemory.Boundary(dock: Dock, width: Dp, height: Dp) {
    val vertical = dock == Dock.Bottom
    val density = LocalDensity.current.density
    val state = rememberDraggableState { delta ->
        val dp = delta / density
        when (dock) {
            Dock.Left -> docks.leftWidth = (docks.leftWidth + dp).coerceIn(184f, width.value * 0.28f)
            Dock.Right -> docks.rightWidth = (docks.rightWidth - dp).coerceIn(264f, width.value * 0.39f)
            Dock.Bottom -> docks.bottomHeight = (docks.bottomHeight - dp).coerceIn(160f, maxOf(160f, height.value * 0.48f))
        }
    }
    Box((if (vertical) Modifier.fillMaxWidth().height(8.dp) else Modifier.fillMaxHeight().width(8.dp))
        .draggable(state, if (vertical) Orientation.Vertical else Orientation.Horizontal),
        contentAlignment = Alignment.Center) {
        if (vertical) HorizontalDivider() else VerticalDivider()
    }
}

@Composable internal fun VibeMemory.ProjectPicker(model: AppModel) {
    val local by model.local.collectAsState()
    var open by remember { mutableStateOf(false) }
    Box {
        Row(Modifier.height(VibeTarget).semantics {
            if (!onHome && !loadingPage && project != null)
                contentDescription = "${project?.name} · ${clients[host]?.host?.alias ?: host}"
        }.clickable(role = Role.Button) { open = true }
            .padding(horizontal = 8.dp),verticalAlignment = Alignment.CenterVertically) {
            Text(if (onHome || loadingPage) t("vibe.projects") else project?.name ?: t("vibe.projects"),
                Modifier.weight(1f,fill=false), maxLines=1, overflow=TextOverflow.Ellipsis,
                fontSize=14.sp,fontWeight=FontWeight.SemiBold)
            Icon(UiIcons.chevronDown,null,Modifier.size(20.dp))
        }
        DropdownMenu(open, onDismissRequest = { open = false }, modifier = Modifier.widthIn(max = 360.dp).heightIn(max = 384.dp)) {
            for (id in (local.preferences.vibeRecent.keys + hosts.keys).distinct()) {
                val alias = local.hosts.find { it.id == id }?.alias ?: clients[id]?.host?.alias ?: continue
                val items = hosts[id]?.projects.orEmpty().map { it.id to it.name } +
                    local.preferences.vibeRecent[id].orEmpty().map { it.id to it.name }
                for ((pid,name) in items.distinctBy { it.first }) {
                    DropdownMenuItem(text = { Text("$name · $alias", maxLines=1, overflow=TextOverflow.Ellipsis) },
                        onClick = { open=false;openProject(id,pid) })
                }
            }
            DropdownMenuItem(text = { Text(t("vibe.manage_projects")) }, leadingIcon = { UiGlyph(UiIcons.plus) },
                onClick = { open=false;go(Projects) })
        }
    }
}

@Composable internal fun VibeMemory.BottomTools(layout: VibeLayout) {
    val focus = LocalFocusManager.current
    Row(Modifier.fillMaxWidth().height(VibeTarget).background(MaterialTheme.colorScheme.surfaceContainer),
        verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()),verticalAlignment = Alignment.CenterVertically) {
            if (!onHome) VTab(t("vibe.shell"),layout.bottom==Terminal,toggle = true) {
                focus.clearFocus()
                if (layout.bottom==Terminal) docks.close(Dock.Bottom) else docks.openBottom(Terminal)
            }
            listOf(if (onHome) "vibe.home_logs" else "vibe.logs","vibe.problems","vibe.history").forEachIndexed { i,label ->
                val active = layout.bottom==Logs && logState.tab==i
                VTab(t(label),active,toggle = true) {
                    if (active) docks.close(Dock.Bottom)
                    else { logState.tab=i; docks.openBottom(Logs) }
                }
            }
        }
        if (!onHome) UsageStrip(host, Modifier.weight(1.4f))
        if (layout.bottom != null) DockButtons(Dock.Bottom)
        if (!onHome) VLabel(listOfNotNull(clients[host]?.host?.alias,t(if (overview.connected)
            "hierarchy.connected" else "common.disconnected")).joinToString(" · "), Modifier.widthIn(max=196.dp).padding(end=VibeInset))
    }
}
