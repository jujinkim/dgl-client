package kim.jujin.dglc

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.t
import kim.jujin.dglc.ui.*
import kotlin.test.*

class MobileChromeTest {
    @Test fun manualToolbarAndSectionsStayReachableWithLongAliases() {
        val host = "lab".repeat(120)
        for ((width, height, scale) in listOf(Triple(320, 640, 1f), Triple(360, 640, 2f), Triple(844, 390, 1f))) {
            val actions = mutableListOf<String>()
            inspectVibePanel(width, height, scale, {
                Column {
                    ManualHeader(width.dp, host, null, { actions += "mode" }, { actions += "settings" }, {}) {
                        MobileHeaderMenu("menu", emptyList())
                        for (list in listOf(NotificationList.Session, NotificationList.General)) MobileNotificationButton(list, 1, {}) {}
                    }
                    Spacer(Modifier.weight(1f))
                    ManualNavigation(width.dp, height < 420, true, true, false, true,
                        { actions += "hosts" }, { actions += "terminal" }, { actions += "tmux" }, { actions += "files" })
                }
            }) { nodes ->
                fun button(text: String) = nodes.single { node ->
                    node.config.contains(SemanticsActions.OnClick) &&
                        (node.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(text) == true ||
                            node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == text } == true)
                }
                val top = listOf(button(t("vibe.switch_vibe")), button("menu"), button(t("notification.session") + " 1"),
                    button(t("notification.general") + " 1"), button(t("common.settings")))
                val sections = listOf(button(t("common.hosts")), button(t("common.terminal")),
                    button("SFTP"), button(t("mobile.manage_tmux")))
                for (row in listOf(top, sections)) {
                    val rects = row.map { it.boundsInRoot }
                    assertEquals(0f, rects.first().left)
                    assertEquals(width.toFloat(), rects.last().right)
                    assertTrue(rects.all { it.width >= 48 && it.height >= 48 } && rects.zipWithNext().all { (a, b) -> a.right <= b.left },
                        "$width x $height $rects")
                }
                assertEquals(height.toFloat(), sections.first().boundsInRoot.bottom)
                assertEquals(listOf(false, false, true, null), sections.map { it.config.getOrNull(SemanticsProperties.Selected) })
                for (node in listOf(top.first(), top.last()) + sections)
                    assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
                assertEquals(listOf("mode", "settings", "hosts", "terminal", "files", "tmux"), actions)
            }
        }
    }

    @Test fun keyboardReplacesTheNavigationRowWithoutResizingTheRemoteGrid() {
        for (height in listOf(272, 377, 740)) for (ime in listOf(0, 24, 48, 80, 144)) {
            var logical = -1
            var visible = -1
            inspectVibePanel(360, height - ime, content = {
                CompositionLocalProvider(LocalTerminalOcclusion provides WindowInsets(bottom = ime)) {
                    MobileTerminalLayout(header = { Spacer(Modifier.height(132.dp)) }, terminal = {
                        val occlusion = LocalTerminalOcclusion.current
                        val density = LocalDensity.current
                        Box(Modifier.fillMaxSize().onGloballyPositioned {
                            visible = it.size.height
                            logical = visible + occlusion.getBottom(density)
                        })
                    }, navigation = { Spacer(Modifier.height(48.dp)) }, tools = { Spacer(Modifier.height(70.dp)) })
                }
            }) {
                assertEquals(mobileTerminalHeight(height, 70 + 48, 132, 48), logical, "height=$height keyboard=$ime")
                assertTrue(visible in 48..logical)
                if (ime <= 48) assertEquals(logical, visible)
            }
        }
    }

    @Test fun shortScreensReserveInputAndKeepThePanGridStable() {
        val bottom = 70 + 36
        assertEquals(48, mobileTerminalHeight(272, bottom, 169, 48))
        assertEquals(102, mobileTerminalHeight(377, bottom, 169, 48))
        for (height in listOf(272, 377, 752)) for (header in listOf(101, 169, 220)) {
            val logical = mobileTerminalHeight(height, bottom, header, 48)
            for (ime in 0..height) {
                val space = height - ime
                val top = minOf(header, mobileHeaderLimit(space, bottom, 48))
                val visible = mobileTerminalHeight(space, bottom, header, 48)
                assertEquals(space, top + visible + minOf(bottom, space))
                assertTrue(visible in 0..logical && logical - visible <= ime)
                assertTrue(visible >= (space - bottom).coerceIn(0, 48))
            }
        }
    }

    @Test fun notificationPositionRespectsAnchorScreenInsetsAndKeyboard() {
        val phone = NotificationPopupPosition(IntRect(0, 24, 320, 740), 8)
        val anchor = IntRect(224, 28, 272, 76)
        assertEquals(IntOffset(72, 76), phone.calculatePosition(anchor, IntSize(320, 760), LayoutDirection.Ltr, IntSize(200, 300)))
        assertEquals(IntOffset(8, 76), phone.calculatePosition(anchor, IntSize(320, 760), LayoutDirection.Rtl, IntSize(304, 480)))
        val keyboard = NotificationPopupPosition(IntRect(16, 24, 823, 400), 8)
        assertEquals(IntOffset(444, 76), keyboard.calculatePosition(IntRect(756, 28, 804, 76), IntSize(839, 1000),
            LayoutDirection.Ltr, IntSize(360, 316)))
    }
}
