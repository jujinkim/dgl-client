package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.*
import kim.jujin.dglc.AppModel
import kim.jujin.dglc.core.*

/** One device-wide choice for every host and project. The host freezes it for each run. */
internal fun AppModel.setVibeYolo(on: Boolean): Boolean = runCatching {
    modify { it.copy(preferences = it.preferences.copy(vibeYolo = on)) }
}.onFailure { vibe.warning = tr("app.settings_save_failed", it.message.orEmpty()) }.isSuccess

@Composable internal fun YoloToggle(checked: Boolean, change: (Boolean) -> Unit) =
    SettingsToggleRow(t("vibe.yolo"), checked, "${t("vibe.yolo_hint")} ${t("vibe.yolo_scope")}", onChange = change)

@Composable internal fun VibePermissionSettings(model: AppModel, preferences: Preferences) {
    SettingsGroup(t("vibe.title")) {
        YoloToggle(preferences.vibeYolo == true) { model.setVibeYolo(it) }
        val store = model.vibeDrafts
        if (store.available) {
            SettingsDivider()
            SettingsToggleRow(t("vibe.draft_restore"), store.enabled, t("vibe.draft_restore_note"), onChange = store::turn)
            if (store.problem.isNotEmpty()) Text(store.problem, Modifier.padding(horizontal = SettingsSpacing.rowH, vertical = 6.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        }
    }
}

@Composable internal fun YoloChip(checked: Boolean, change: (Boolean) -> Unit) {
    val mode = t(if (checked) "vibe.on" else "vibe.off")
    val name = t("vibe.yolo")
    VAction("${t("vibe.yolo_short")} $mode", checked, Modifier.widthIn(max = 104.dp).semantics {
        contentDescription = name
        stateDescription = mode
    }, maxLines = 2) { change(!checked) }
}

/** Only for the next request of this chat. It turns itself off once that has been accepted. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable internal fun VibeMemory.PlanChip() {
    val mode = t(if (planning) "vibe.on" else "vibe.off")
    val name = t("vibe.plan_mode")
    TooltipBox(positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
        tooltip = { PlainTooltip { Text(t("vibe.plan_mode_hint")) } }, state = rememberTooltipState(), focusable = false) {
        VAction("$name $mode", planning, Modifier.widthIn(max = 104.dp).semantics {
            contentDescription = name
            stateDescription = mode
        }, maxLines = 2) { planning = !planning }
    }
}

/** Shown once before the first workspace. Only Start saves the choice; back returns to manual mode. */
@Composable internal fun VibeIntro(model: AppModel, manual: () -> Unit, settings: () -> Unit) {
    var yolo by remember { mutableStateOf(true) }
    fun leave() {
        // A session handed over from manual mode must not reopen on the next visit.
        model.vibe.prompt = null
        manual()
    }
    VibeBack(true, ::leave)
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).onPreviewKeyEvent {
        (it.type == KeyEventType.KeyDown && it.key == Key.Escape).also { escape -> if (escape) leave() }
    }) {
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            WorkspaceToolbar(maxWidth, vibe = true, ::leave, settings) {
                Text(t("vibe.title"), Modifier.padding(start = VibeInset), fontWeight = FontWeight.Bold, fontSize = 15.sp)
            }
        }
        Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
            Column(Modifier.widthIn(max = 520.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(t("vibe.intro_title"), Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
                Text(t("vibe.intro_hint"), color = MaterialTheme.colorScheme.onSurfaceVariant)
                SettingsGroup(null) { YoloToggle(yolo) { yolo = it } }
                if (model.vibe.warning.isNotEmpty()) Text(model.vibe.warning, color = MaterialTheme.colorScheme.error)
                VAction(t("vibe.intro_start"), modifier = Modifier.align(Alignment.End).widthIn(min = 96.dp),
                    style = VActionStyle.Primary) { if (model.setVibeYolo(yolo)) model.vibe.warning = "" }
            }
        }
    }
}
