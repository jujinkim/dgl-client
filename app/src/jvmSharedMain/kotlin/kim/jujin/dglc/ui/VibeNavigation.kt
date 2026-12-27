package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.t
import kim.jujin.dglc.ui.VibeScreen.*

private data class Destination(val screen: VibeScreen, val label: String, val icon: ImageVector)

private val home = Destination(Home, "vibe.home", UiIcons.home)
private val projects = Destination(Projects, "vibe.projects", UiIcons.projects)
private val settings = Destination(Settings, "common.settings", UiIcons.settings)
private val homePages = listOf(home, projects, Destination(Tasks, "vibe.tasks", UiIcons.tasks), settings)
private val projectPages = listOf(
    Destination(Chat, "vibe.chat", UiIcons.response),
    Destination(Files, "vibe.files", UiIcons.folder),
    Destination(Changes, "vibe.diff", UiIcons.changes),
    Destination(Logs, "vibe.logs", UiIcons.history),
    Destination(Terminal, "vibe.shell", UiIcons.terminal),
    projects, settings, home,
)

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
        UiGlyph(icon, tint = foreground)
        if (showLabel) Text(label, color = foreground, fontSize = 12.sp, lineHeight = 16.sp,
            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable internal fun VibeMemory.Navigation(
    width: Dp, project: Boolean, compact: Boolean, dock: Boolean, manual: () -> Unit, previous: () -> Unit,
) {
    val pages = if (project) projectPages else homePages
    val medium = width >= 600.dp && width < 840.dp
    val scale = LocalDensity.current.fontScale
    val slots = ((width - if (compact) VibeTarget else 0.dp) / VibeTarget).toInt()
    val limit = if (project && width < 600.dp) 5 else pages.size
    val overflow = compact || pages.size > minOf(slots, limit)
    val visible = if (overflow) minOf(limit, (slots - 1).coerceAtLeast(1)) else pages.size
    val showLabel = !compact && width / (visible + if (overflow) 1 else 0) >= 52.dp * scale
    var menu by remember(screen, compact, visible) { mutableStateOf(false) }
    fun open(page: VibeScreen) {
        menu = false
        when {
            project && page == Projects && medium -> projectSheet = true
            project && page == Logs && dock -> logPanel = !logPanel
            project -> showScreen(page)
            else -> go(page)
        }
    }
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer),
        verticalAlignment = Alignment.CenterVertically) {
        if (compact) VIcon(UiIcons.arrowLeft, t("vibe.previous"), click = previous)
        for (page in pages.take(visible)) {
            val active = when (page.screen) {
                Chat -> screen in listOf(Chat, Models, Approval)
                Files -> screen == Files || screen == Code
                Changes -> screen == Changes || screen == Diff
                Logs -> screen == Logs || dock && logPanel
                else -> page.screen == screen
            }
            NavItem(t(page.label), page.icon, active, showLabel, Modifier.weight(1f)) { open(page.screen) }
        }
        if (overflow) Box(Modifier.weight(1f)) {
            NavItem(t("common.more"), UiIcons.more, menu, showLabel, Modifier.fillMaxWidth(), menu = true) { menu = true }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                for (page in pages.drop(visible)) {
                    DropdownMenuItem(text = { Text(t(page.label)) }, leadingIcon = { UiGlyph(page.icon) },
                        onClick = { open(page.screen) })
                }
                if (compact) DropdownMenuItem(text = { Text(t("vibe.manual")) }, onClick = { menu = false; manual() })
            }
        }
    }
}
