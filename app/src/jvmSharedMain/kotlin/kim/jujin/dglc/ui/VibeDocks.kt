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
    var maximized by mutableStateOf<Dock?>(null)
    var leftWidth by mutableFloatStateOf(240f)
    var rightWidth by mutableFloatStateOf(344f)
    var bottomHeight by mutableFloatStateOf(240f)

    fun layout(width: Int, height: Int, screen: VibeScreen, split: Boolean, keyboard: Boolean,
               windowHeight: Int = height, terminalInput: Boolean = false): VibeLayout {
        // Use the window before IME insets so a phone in landscape stays on its
        // current page and a keyboard cannot turn a tablet into a phone.
        if (!wideWorkspace(width, windowHeight)) return VibeLayout(false, true, null, null, null,
            !keyboard && height >= 240 && screen != HomeLogs)
        val project = screen !in listOf(Home, HomeLogs)
        val editing = screen == Code || screen == Diff
        val full = maximized
        val twoColumns = width < 1200
        val showInspector = preferInspector && project && !split && !hideInspector && inspector != screen
        val left = when {
            full != null && full != Dock.Left -> null
            full == Dock.Left -> explorer ?: if (project) Files else Projects
            keyboard || hideExplorer || screen in listOf(Files, Changes) -> null
            twoColumns && showInspector -> null
            !project -> Projects.takeIf { width >= 1200 || explorer == Projects }
            else -> explorer ?: if (width >= 1200) (if (screen == Diff) Changes else Files) else null
        }
        val right = when {
            !project || full != null && full != Dock.Right -> null
            full == Dock.Right -> inspector ?: Chat
            hideInspector || split || left != null && twoColumns -> null
            keyboard && !(editing && inspector != Tasks) -> null
            else -> inspector ?: Chat.takeIf { editing }
        }?.takeUnless { it == screen && full != Dock.Right }
        val tray = when {
            full == Dock.Bottom -> bottom
            full != null || keyboard && !(bottom == Terminal && terminalInput) -> null
            else -> bottom
        }
        return VibeLayout(true, full == null || (left == null && right == null && tray == null),
            left, right, tray, false)
    }

    fun revealChat() {
        maximized = null
        hideInspector = false
        preferInspector = false
        inspector = null
    }

    fun close(dock: Dock) {
        maximized = null
        when (dock) {
            Dock.Left -> hideExplorer = true
            Dock.Right -> hideInspector = true
            Dock.Bottom -> bottom = null
        }
    }

    fun maximize(dock: Dock) {
        maximized = dock.takeUnless { it == maximized }
    }

    fun explore(page: VibeScreen, visible: VibeScreen?) {
        maximized = null
        hideExplorer = visible == page
        preferInspector = false
        explorer = page
    }

    fun inspect(page: VibeScreen, visible: VibeScreen?, split: Boolean) {
        hideInspector = visible == page
        preferInspector = !hideInspector
        inspector = page
        maximized = Dock.Right.takeIf { split && !hideInspector }
    }

    fun openBottom(page: VibeScreen) {
        maximized = null
        bottom = page
    }
}

internal enum class VibeCategory(val title: String) {
    Agents("vibe.agent_connections"), ModelsRoles("vibe.models_roles"),
    Collaboration("vibe.collaboration"), Git("vibe.git_work"),
}
