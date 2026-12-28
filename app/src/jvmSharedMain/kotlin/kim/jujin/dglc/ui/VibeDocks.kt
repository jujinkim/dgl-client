package kim.jujin.dglc.ui

import androidx.compose.runtime.*
import kim.jujin.dglc.ui.VibeScreen.*

internal enum class Dock { Left, Right, Bottom }

internal data class VibeLayout(
    val wide: Boolean,
    val center: Boolean,
    val left: VibeScreen?,
    val right: VibeScreen?,
    val bottom: VibeScreen?,
    val phoneNav: Boolean,
)

// Resizing and the IME only affect what can be drawn. They never edit the
// user's tab geometry, selected tool, dimensions or working page.
internal class VibeDocks {
    var explorer by mutableStateOf<VibeScreen?>(null)
    var hideExplorer by mutableStateOf(false)
    var inspector by mutableStateOf<VibeScreen?>(null)
    private var preferInspector by mutableStateOf(false)
    var hideInspector by mutableStateOf(false)
    var bottom by mutableStateOf<VibeScreen?>(null)
    var trayMaximized by mutableStateOf(false)
    var leftWidth by mutableFloatStateOf(240f)
    var rightWidth by mutableFloatStateOf(344f)
    var bottomHeight by mutableFloatStateOf(240f)

    fun layout(width: Int, height: Int, screen: VibeScreen, split: Boolean, keyboard: Boolean,
               windowHeight: Int = height, terminalInput: Boolean = false): VibeLayout {
        // Use the window before IME insets so a phone in landscape stays on its
        // current page and a keyboard cannot turn a tablet into a phone.
        if (!wideWorkspace(width, windowHeight)) return VibeLayout(false, true, null, null, null,
            !keyboard && height >= 240)
        val project = screen !in listOf(Home, HomeLogs)
        val editing = screen == Code || screen == Diff
        if (trayMaximized && bottom != null && screen !in listOf(Terminal, Logs, HomeLogs)) {
            return VibeLayout(true, false, null, null, bottom, false)
        }
        // A side tool never replaces the workspace. Reserve the rest for the
        // selected page and only open a side explicitly beside split groups.
        val oneSide = width < 1200 || split
        val showInspector = preferInspector && project && !hideInspector && inspector != screen
        val left = when {
            keyboard || hideExplorer || screen in listOf(Files, Changes) -> null
            oneSide && showInspector -> null
            !project -> Projects.takeIf { !oneSide || explorer == Projects }
            else -> explorer ?: if (!oneSide) (if (screen == Diff) Changes else Files) else null
        }
        val right = when {
            !project || hideInspector || left != null && oneSide -> null
            split && !showInspector -> null
            keyboard && inspector != Chat && !(editing && inspector == null) -> null
            else -> inspector ?: Chat.takeIf { editing }
        }?.takeUnless { it == screen }
        val tray = bottom.takeUnless { keyboard && !(it == Terminal && terminalInput) }
        return VibeLayout(true, true, left, right, tray, false)
    }

    fun revealChat() {
        trayMaximized = false
        hideInspector = false
        preferInspector = false
        inspector = null
    }

    fun close(dock: Dock) {
        trayMaximized = false
        when (dock) {
            Dock.Left -> hideExplorer = true
            Dock.Right -> hideInspector = true
            Dock.Bottom -> bottom = null
        }
    }

    fun explore(page: VibeScreen, visible: VibeScreen?) {
        trayMaximized = false
        hideExplorer = visible == page
        preferInspector = false
        explorer = page
    }

    fun inspect(page: VibeScreen, visible: VibeScreen?) {
        hideInspector = visible == page
        preferInspector = !hideInspector
        inspector = page
        trayMaximized = false
    }

    fun openBottom(page: VibeScreen) {
        trayMaximized = false
        bottom = page
    }
}

internal enum class VibeCategory(val title: String) {
    Agents("vibe.agent_connections"), ModelsRoles("vibe.models_roles"),
    Collaboration("vibe.collaboration"), Git("vibe.git_work"),
}
