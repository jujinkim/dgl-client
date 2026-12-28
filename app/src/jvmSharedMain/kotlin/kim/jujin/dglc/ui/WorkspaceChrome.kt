package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.*

// A short landscape phone still needs navigation between single pages.
internal fun wideWorkspace(width: Int, windowHeight: Int) = width >= 840 && windowHeight >= 440

/** The same two corners as the desktop toolbar, including before opening a host. */
@Composable internal fun WorkspaceToolbar(
    width: Dp, vibe: Boolean, toggleMode: () -> Unit, settings: () -> Unit, content: @Composable RowScope.() -> Unit,
) {
    Row(Modifier.fillMaxWidth().height(VibeTarget).background(MaterialTheme.colorScheme.surfaceContainer),
        verticalAlignment = Alignment.CenterVertically) {
        VIcon(if (vibe) UiIcons.terminal else UiIcons.vibe,
            t(if (vibe) "vibe.switch_manual" else "vibe.switch_vibe"), click = toggleMode)
        if (width >= 560.dp) Text("DGL", Modifier.padding(end = 12.dp), fontSize = 15.sp, fontWeight = FontWeight.Bold)
        VerticalDivider(Modifier.height(22.dp))
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, content = content)
        VIcon(UiIcons.settings, t("common.settings"), click = settings)
    }
    HorizontalDivider()
}

@Composable internal fun NavItem(
    label: String, icon: ImageVector, active: Boolean, showLabel: Boolean, modifier: Modifier,
    menu: Boolean = false, enabled: Boolean = true, description: String = label, click: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val foreground = when {
        !enabled -> colors.onSurface.copy(alpha = 0.38f)
        active -> colors.primary
        else -> colors.onSurfaceVariant
    }
    Column(modifier.height(VibeTarget)
        .background(if (active) colors.secondaryContainer else Color.Transparent)
        .activeTab(active, colors.primary)
        .semantics {
            if (!menu) selected = active
            if (!showLabel || description != label) contentDescription = description
        }
        .clickable(enabled = enabled, role = if (menu) Role.Button else Role.Tab, onClick = click),
        verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
        Icon(icon, null, Modifier.size(20.dp), tint = foreground)
        if (showLabel) Text(label, color = foreground, fontSize = 12.sp, lineHeight = 16.sp,
            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable internal fun ManualNavigation(
    width: Dp, compact: Boolean, hasClient: Boolean, hasFiles: Boolean, showingHosts: Boolean, showingFiles: Boolean,
    hosts: () -> Unit, terminal: () -> Unit, tmux: () -> Unit, files: () -> Unit,
) {
    val labels = !compact && width / 4 >= 52.dp * LocalDensity.current.fontScale
    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)) {
        NavItem(t("common.hosts"), UiIcons.hosts, showingHosts, labels, Modifier.weight(1f), click = hosts)
        NavItem(t("common.terminal"), UiIcons.terminal, !showingHosts && !showingFiles, labels, Modifier.weight(1f),
            enabled = hasClient, click = terminal)
        if (hasFiles) NavItem("SFTP", UiIcons.folder, !showingHosts && showingFiles, labels, Modifier.weight(1f),
            enabled = hasClient, click = files)
        NavItem("tmux", UiIcons.splitHorizontal, false, labels, Modifier.weight(1f), menu = true,
            enabled = hasClient, description = t("mobile.manage_tmux"), click = tmux)
    }
}

@Composable internal fun ManualRail(
    showingHosts: Boolean, showingFiles: Boolean, hasClient: Boolean, toggleHosts: () -> Unit, toggleFiles: () -> Unit,
) {
    Column(Modifier.width(VibeTarget).fillMaxHeight().background(MaterialTheme.colorScheme.surfaceContainer)
        .verticalScroll(rememberScrollState())) {
        VIcon(UiIcons.hosts, t(if (showingHosts) "workspace.hide_explorer" else "workspace.explorer_title"),
            showingHosts, click = toggleHosts)
        VIcon(UiIcons.folder, t(if (showingFiles) "files.terminal" else "workspace.open_sftp"), showingFiles,
            enabled = hasClient, click = toggleFiles)
    }
    VerticalDivider()
}

@Composable internal fun ManualHostRow(
    host: HostProfile, expanded: Boolean, active: Boolean, toggle: () -> Unit, connect: () -> Unit,
    actions: List<Pair<String, () -> Unit>>,
) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().background(if (active) colors.secondaryContainer else Color.Transparent)
        .currentFrame(active && !expanded), verticalAlignment = Alignment.CenterVertically) {
        VIcon(if (expanded) UiIcons.chevronDown else UiIcons.chevronRight,
            tr("common.label_state", host.alias, t(if (expanded) "common.collapse" else "common.expand")),
            click = toggle)
        Column(Modifier.weight(1f).heightIn(min = VibeTarget)
            .clickable(onClickLabel = t("common.connect"), role = Role.Button, onClick = connect)
            .padding(vertical = 6.dp), verticalArrangement = Arrangement.Center) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (host.favorite) Icon(UiIcons.star, t("host.favorite"), Modifier.size(16.dp))
                Text(displayTreeText(host.alias), fontSize = 14.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Text("${host.username}@${host.hostname}:${host.port}", style = MaterialTheme.typography.bodySmall,
                color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (host.lastConnected != 0L) {
                val last = java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.SHORT, java.text.DateFormat.SHORT)
                Text(t("host.last_connected") + last.format(java.util.Date(host.lastConnected)),
                    style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        TreeMenu(tr("common.menu_for", host.alias), listOf(t("common.connect") to connect) + actions)
    }
}
