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
private val primary = listOf(chatTool, files, changesTool, tasks, terminal)
internal val phoneLabels get() = primary.map { it.label } + "common.more"

/** A section switch returns to the open document, a second tap opens its tree. */
internal fun VibeMemory.openSection(to: VibeScreen) {
    when {
        to == screen -> Unit
        to in listOf(Home, HomeLogs, Settings, Projects) -> go(to)
        to == Usage -> showUsage()
        project == null || onHome -> go(Projects)
        to == Files && screen != Code && current != null -> go(Code, tab = true)
        else -> showScreen(to, tab = true)
    }
}

@Composable internal fun VibeMemory.Navigation(width: Dp, compact: Boolean) {
    val focus = LocalFocusManager.current
    var menu by remember(screen) { mutableStateOf(false) }
    fun open(to: VibeScreen) {
        menu = false
        focus.clearFocus()
        openSection(to)
    }
    // The overview has no active project. Give its buttons real destinations.
    val direct = when {
        onHome -> listOf(home, projects, logs.copy(screen = HomeLogs), settings)
        width < 288.dp -> primary - tasks
        width >= 600.dp -> primary + listOf(logs, projects, usage)
        width >= 480.dp -> primary + logs
        else -> primary
    }
    val count = direct.size + if (onHome) 0 else 1
    val labels = !compact && width / count >= 52.dp * LocalDensity.current.fontScale
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer),
        verticalAlignment = Alignment.CenterVertically) {
        for (page in direct) {
            val active = page.screen == screen || page.screen == popup || page.screen == Files && screen == Code ||
                page.screen == Changes && screen == Diff
            val label = if (page == settings) t("vibe.agent") else t(page.label)
            val description = if (page.screen == HomeLogs) t("vibe.home_logs") else t(page.label)
            NavItem(label, page.icon, active, labels, Modifier.weight(1f), description = description) { open(page.screen) }
        }
        if (!onHome) Box(Modifier.weight(1f)) {
            val others = listOf(projects, tasks, usage, logs, settings, home) - direct.toSet()
            val active = menu || others.any { it.screen == screen || it.screen == popup }
            NavItem(t("common.more"), UiIcons.more, active, labels, Modifier.fillMaxWidth(), menu = true) { menu = true }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                for (page in others) DropdownMenuItem(text = { Text(t(page.label)) }, leadingIcon = { UiGlyph(page.icon) },
                    onClick = { open(page.screen) })
            }
        }
    }
}

@Composable internal fun VibeMemory.Rail(model: AppModel, layout: VibeLayout, left: Boolean) {
    val focus = LocalFocusManager.current
    fun item(id: String, page: Destination): RailItem {
        val active = when (page.screen) {
            Home -> onHome
            else -> (if (left) layout.left else layout.right) == page.screen
        }
        return RailItem(id, page.icon, t(page.label), active) {
            focus.clearFocus()
            when {
                page.screen == Home -> go(Home)
                page.screen == Projects -> docks.explore(Projects, layout.left)
                project == null || onHome -> go(Projects)
                left -> {
                    docks.explore(page.screen, layout.left)
                    if (page.screen == Changes && !docks.hideExplorer) loadChanges()
                }
                screen == page.screen -> docks.close(Dock.Right)
                else -> docks.inspect(page.screen, layout.right)
            }
        }
    }
    val items = if (left) listOf(
        item("files", files), item("projects", projects), item("changes", changesTool), item("home", home),
    ) else listOf(
        item("chat", chatTool), item("tasks", tasks), item("usage", usage),
        RailItem("settings", settings.icon, t(settings.label)) { go(Settings) },
    )
    WorkspaceRail(model, if (left) "vibeLeft" else "vibeRight", items) { warning = it }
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
    if (dock == Dock.Bottom) {
        val full = docks.trayMaximized
        VIcon(if (full) UiIcons.restore else UiIcons.expand, t(if (full) "vibe.restore" else "vibe.expand")) {
            docks.trayMaximized = !full
        }
    }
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

/** The overview opens Vibe, so its title tells what to expect. */
internal fun homeTitle() = "${t("vibe.home")} (experimental)"

@Composable internal fun VibeMemory.ProjectTitle(title: String?, modifier: Modifier = Modifier, click: () -> Unit) {
    val projectsLabel = t("vibe.projects")
    Row(modifier.height(VibeTarget).semantics {
        if (!onHome && !loadingPage && project != null)
            contentDescription = "${project?.name} · ${clients[host]?.host?.alias ?: host}"
    }.clickable(role = Role.Button, onClickLabel = projectsLabel, onClick = click)
        .padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        val name = if (onHome || loadingPage) projectsLabel else project?.name ?: projectsLabel
        val twoLines = title != null && !onHome && LocalDensity.current.fontScale <= 1.3f
        Column(Modifier.weight(1f, fill = title != null)) {
            if (twoLines) Text(name, fontSize = 11.sp, lineHeight = 14.sp, maxLines = 1,
                color = MaterialTheme.colorScheme.onSurfaceVariant, overflow = TextOverflow.Ellipsis)
            Text(title ?: name, maxLines = 1, overflow = TextOverflow.Ellipsis, lineHeight = 18.sp,
                fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        }
        Icon(UiIcons.chevronDown, null, Modifier.size(20.dp))
    }
}

@Composable internal fun VibeMemory.ProjectPicker(model: AppModel) {
    val local by model.local.collectAsState()
    var open by remember { mutableStateOf(false) }
    Box {
        ProjectTitle(null) { open = true }
        DropdownMenu(open, onDismissRequest = { open = false }, modifier = Modifier.widthIn(max = 360.dp).heightIn(max = 384.dp)) {
            for (id in (local.preferences.vibeRecent.keys + hosts.keys).distinct()) {
                val alias = local.hosts.find { it.id == id }?.alias ?: clients[id]?.host?.alias ?: continue
                val items = hosts[id]?.projects.orEmpty().map { it.id to it.name } +
                    local.preferences.vibeRecent[id].orEmpty().map { it.id to it.name }
                for ((pid,name) in items.distinctBy { it.first }) {
                    if (local.preferences.projectHidden(id, pid)) continue
                    DropdownMenuItem(text = { Text("$name · $alias", maxLines=1, overflow=TextOverflow.Ellipsis) },
                        onClick = { open = false; openProjectByName(id, pid) })
                }
            }
            DropdownMenuItem(text = { Text(t("vibe.manage_projects")) }, leadingIcon = { UiGlyph(UiIcons.plus) },
                onClick = { open=false;go(Projects) })
        }
    }
}

@Composable internal fun VibeMemory.BottomTools(layout: VibeLayout) {
    val focus = LocalFocusManager.current
    Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget).background(MaterialTheme.colorScheme.surfaceContainer),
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
