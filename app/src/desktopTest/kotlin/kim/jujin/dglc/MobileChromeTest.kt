package kim.jujin.dglc

import androidx.compose.ui.unit.*
import kim.jujin.dglc.ui.NotificationPopupPosition
import kim.jujin.dglc.ui.mobileHeaderLimit
import kim.jujin.dglc.ui.mobileTerminalHeight
import kotlin.test.*

class MobileChromeTest {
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
