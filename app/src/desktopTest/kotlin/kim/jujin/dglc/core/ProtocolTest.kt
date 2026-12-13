package kim.jujin.dglc.core

import kotlinx.serialization.json.jsonPrimitive
import kotlin.test.*

class ProtocolTest {
    // MigrationContractTest covers the wire contents at every split. These errors
    // must also be reported immediately, even if the stream is never closed.
    @Test fun malformedAndOversizedMessagesFailClosed() {
        for (wire in listOf("%end 1 1 1\n", "%begin bad\n", "%output %x a\n", "%output %1 \\999\n", "%output %1 \\400\n", "%extended-output %1 bad\n")) {
            assertFailsWith<ProtocolException> { ControlParser().feed(wire.encodeToByteArray()) }
        }
        assertFailsWith<ProtocolException> { ControlParser(8).feed("123456789".encodeToByteArray()) }
        assertFailsWith<ProtocolException> { ControlParser(maxResponse = 2).feed("%begin 1 1 1\nabc\n".encodeToByteArray()) }
        val partial = ControlParser(); partial.feed("%begin 1 1 1\n".encodeToByteArray())
        assertFailsWith<ProtocolException> { partial.finish() }
    }
    @Test fun inputIsHexAndPaneCommandsValidateTargetsAndDirections() {
        val payload = "a'; kill-server; \$(touch nope)\r\n한글"
        val wire = TmuxWire.send("%0", payload.encodeToByteArray()).wire
        assertTrue(wire.matches(Regex("send-keys -H -t '%0' (?:[0-9a-f]{2} ?)+")))
        for (reject in listOf({ TmuxCommand.newSession("x\nkill-server") }, { TmuxCommand.killPane("%1; kill-server") },
                { TmuxWire.focusPane("%1", 'X') }, { TmuxCommand.focusPane("%1", 'X') },
                { TmuxWire.focusPane("%1; kill-server", 'L') }, { TmuxCommand.focusPane("%1; kill-server", 'L') })) {
            assertFailsWith<IllegalArgumentException> { reject() }
        }
        for (direction in "LRUD") {
            val command = TmuxCommand.focusPane("%12", direction)
            assertEquals("focusPane", command.operation["op"]?.jsonPrimitive?.content)
            assertEquals("select-pane -t '%12' -$direction", TmuxWire.of(command).wire)
            assertEquals("resize-pane -t '%12' -$direction 3", TmuxWire.of(TmuxCommand.resizePane("%12", direction)).wire)
        }
    }
    @Test fun retryAndInputGates() {
        assertTrue(RetryPolicy.retryable(Failure.Network))
        for (failure in Failure.entries.filter { it != Failure.Network }) assertFalse(RetryPolicy.retryable(failure))
        assertEquals(0, RetryPolicy.delayMillis(0))
        assertEquals(1000, RetryPolicy.delayMillis(20))
        for (phase in Phase.entries) assertEquals(phase == Phase.Ready || phase == Phase.Shell, ConnectionStatus(phase).acceptsInput)
    }
    @Test fun supportedTmuxVersions() {
        assertTrue(supportsTmux("tmux 3.3a\n")); assertTrue(supportsTmux("tmux 3.7c"))
        assertFalse(supportsTmux("tmux 3.2")); assertFalse(supportsTmux("tmux next-3.8")); assertFalse(supportsTmux("tmux 9.1"))
    }
}
