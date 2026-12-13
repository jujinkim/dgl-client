package kim.jujin.dglc.core

import kotlinx.serialization.json.Json
import kotlin.test.*

class TerminalInputTest {
    @Test fun binaryMouseReportsPreserveEveryByteAndRejectInvalidInput() {
        val data = (0..255).map { it.toChar() }.joinToString("")
        assertContentEquals(ByteArray(256) { it.toByte() }, TerminalInput.decodeBinary(data))
        assertContentEquals(byteArrayOf(27, 91, 77, 32, 133.toByte(), 53), TerminalInput.decodeBinary("\u001b[M \u00855"))
        assertEquals(65536, TerminalInput.decodeBinary("\u00ff".repeat(65536)).size)
        assertFailsWith<IllegalArgumentException> { TerminalInput.decodeBinary("a".repeat(65537)) }
        assertFailsWith<IllegalArgumentException> { TerminalInput.decodeBinary("한") }
        assertFailsWith<IllegalArgumentException> { TerminalInput.decodeBinary("😀") }
    }

    @Test fun volumeBindingsValidateShortcutStepsAndMacroSize() {
        assertNull(VolumeBinding().bytes())
        assertFailsWith<IllegalArgumentException> { VolumeBinding(VolumeAction.Shortcut, listOf(MacroStep.Text("a"))).bytes() }
        val steps = listOf(MacroStep.Text("한".repeat(21845)), MacroStep.Key(TerminalKey.Enter))
        assertEquals(65536, VolumeBinding(VolumeAction.Macro, steps).bytes()?.size)
        assertFailsWith<IllegalArgumentException> { VolumeBinding(VolumeAction.Shortcut, steps).bytes() }
    }

    @Test fun shortcutPreviewPreservesOriginalOrderAndModifierOnlyListsRoundTrip() {
        assertEquals(listOf("Esc", "Tab", "Enter", "Shift+Tab", "Shift+←", "Ctrl+C", "Ctrl+D", "Ctrl+J", "Ctrl+L", "↑", "↓", "←", "→", "Home", "End"),
            TerminalKey.defaultShortcuts.map { it.label })
        val original = TerminalShortcut.defaultShortcuts
        val preview = moveShortcut(original, 2, 0)
        assertEquals(listOf(TerminalShortcut.Alt, TerminalShortcut.Ctrl, TerminalShortcut.Shift), preview.take(3))
        assertEquals(TerminalShortcut.Ctrl, original.first())
        assertEquals(original, moveShortcut(original, -1, 0))

        val state = LocalState(preferences = Preferences(terminalShortcuts = preview.take(3)))
        val encoded = Json.encodeToString(LocalState.serializer(), state)
        assertEquals(state, Json.decodeFromString<LocalState>(encoded))
    }
}
