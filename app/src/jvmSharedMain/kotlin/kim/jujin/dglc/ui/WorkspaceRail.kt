package kim.jujin.dglc.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitLongPressOrCancellation
import androidx.compose.foundation.gestures.awaitVerticalPointerSlopOrCancellation
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kim.jujin.dglc.AppModel
import kim.jujin.dglc.core.t
import kim.jujin.dglc.core.tr
import kotlin.math.abs

internal class RailItem(
    val id: String, val icon: ImageVector, val description: String,
    val selected: Boolean = false, val enabled: Boolean = true, val click: () -> Unit,
)

/** Keep the first occurrence of each surviving ID, then append new tools in declaration order. */
internal fun railOrder(defaults: Set<String>, saved: List<String>): List<String> =
    (saved.filter { it in defaults } + defaults).distinct()

private fun List<String>.move(from: Int, to: Int) = toMutableList().apply { add(to, removeAt(from)) }

private data class RailDrag(val from: Int, val to: Int) {
    // Outline the picked-up tool and emphasize the leading edge in the direction of travel.
    fun indicator(color: Color) = Modifier.border(2.dp, color).drawWithContent {
        drawContent()
        if (from != to) {
            val stroke = 5.dp.toPx()
            val y = if (to < from) stroke / 2 else size.height - stroke / 2
            drawLine(color, Offset(0f, y), Offset(size.width, y), stroke)
        }
    }
}

private suspend fun PointerInputScope.detectRailDrag(
    count: Int, scroll: ScrollState, haptics: HapticFeedback,
    preview: (RailDrag?) -> Unit, drop: (Int, Int) -> Unit,
) {
    val slot = VibeTarget.roundToPx()
    awaitEachGesture {
        // Hit-test the viewport before translating into scrollable content coordinates.
        fun slotAt(p: Offset): Int? {
            if (p.x < 0 || p.x >= size.width || p.y < 0 || p.y >= size.height) return null
            return (p.y.toInt() + scroll.value) / slot
        }
        val down = awaitFirstDown(requireUnconsumed = false)
        val from = slotAt(down.position) ?: return@awaitEachGesture
        if (from >= count) return@awaitEachGesture
        val mouse = down.type == PointerType.Mouse
        val touchSlop = viewConfiguration.touchSlop
        if (mouse && !currentEvent.buttons.isPrimaryPressed) return@awaitEachGesture
        val start = if (mouse) {
            awaitVerticalPointerSlopOrCancellation(down.id, down.type) { change, _ ->
                // Preserve a click with slight jitter, but allow a short drag into the next slot.
                if (slotAt(change.position) != from || (change.position - down.position).getDistance() > touchSlop) change.consume()
            }
        } else awaitLongPressOrCancellation(down.id)
        if (start == null || start.id != down.id) return@awaitEachGesture
        if (!mouse) {
            if ((start.position - down.position).getDistance() > touchSlop) return@awaitEachGesture
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
        }

        // A hold near a slot boundary can drift onto its neighbour before the timeout.
        var moved = mouse
        fun target(change: PointerInputChange): RailDrag? {
            val to = slotAt(change.position) ?: return null
            if (!moved && abs(change.position.y - start.position.y) > touchSlop) moved = true
            return RailDrag(from, if (moved) to.coerceAtMost(count - 1) else from)
        }
        try {
            preview(target(start))
            while (true) {
                // Once grabbed, intercept even a stationary release before the IconButton clicks.
                val change = awaitPointerEvent(PointerEventPass.Initial).changes.singleOrNull() ?: break
                if (change.id != down.id || change.isConsumed) break
                change.consume()
                if (!change.pressed) {
                    target(change)?.let { drop(from, it.to) }
                    break
                }
                preview(target(change))
            }
        } finally {
            preview(null)
        }
    }
}

@Composable internal fun WorkspaceRail(model: AppModel, rail: String, items: List<RailItem>, onError: (String) -> Unit) {
    val local by model.local.collectAsState()
    val byId = items.associateBy { it.id }
    val order = railOrder(byId.keys, local.preferences.androidSidebarOrder[rail].orEmpty())
    var drag by remember(rail, order) { mutableStateOf<RailDrag?>(null) }
    fun move(from: Int, to: Int): Boolean {
        if (from == to) return false
        val next = order.move(from, to)
        return runCatching {
            model.modify { state ->
                val orders = state.preferences.androidSidebarOrder + (rail to next)
                state.copy(preferences = state.preferences.copy(androidSidebarOrder = orders))
            }
        }.onFailure { onError(tr("app.settings_save_failed", it.message.orEmpty())) }.isSuccess
    }

    val preview = drag
    val visible = preview?.let { order.move(it.from, it.to) } ?: order
    val colors = MaterialTheme.colorScheme
    val scroll = rememberScrollState()
    val haptics = LocalHapticFeedback.current
    Column(Modifier.width(VibeTarget).fillMaxHeight().background(colors.surfaceContainer)
        .pointerInput(model, rail, order) {
            detectRailDrag(order.size, scroll, haptics, { drag = it }, ::move)
        }
        .verticalScroll(scroll)) {
        visible.forEachIndexed { index, id ->
            key(id) {
                val item = byId.getValue(id)
                val outline = if (preview?.to == index) preview.indicator(colors.primary) else Modifier
                VIcon(item.icon, item.description, item.selected, item.enabled, outline.semantics {
                    customActions = buildList {
                        if (index > 0) add(CustomAccessibilityAction(t("common.move_up")) { move(index, index - 1) })
                        if (index < order.lastIndex) add(CustomAccessibilityAction(t("common.move_down")) { move(index, index + 1) })
                    }
                }, item.click)
            }
        }
    }
}
