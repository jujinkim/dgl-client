package kim.jujin.dglc

import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.LocalRepository
import java.nio.file.Files
import kotlin.test.*

class PreferencesTest {
    private val directory = Files.createTempDirectory("dgl-preferences-").toFile()
    private val repository = LocalRepository(directory)

    @AfterTest fun cleanup() {
        directory.deleteRecursively()
    }

    private fun roundTrip(preferences: Preferences): Preferences {
        val state = LocalState(preferences = preferences)
        repository.save(state)
        val restored = LocalRepository(directory).read()
        assertEquals(state, restored)
        return restored.preferences
    }

    @Test fun composerHistoryLimitDefaultsClampsAndSurvivesRestart() {
        assertEquals(10, repository.read().preferences.composerHistoryLimit)
        for ((stored, expected) in listOf(-20 to 1, 0 to 1, 17 to 17, 1000 to 50)) {
            directory.resolve("settings.json").writeText("""{"preferences":{"composerHistoryLimit":$stored}}""")
            val restored = repository.read().preferences
            assertEquals(expected, restored.composerHistoryLimit)
            roundTrip(restored)
        }
    }

    @Test fun keyboardOverridePreservesModeAndUnknownInputSettingsUseDefaults() {
        for (mode in listOf("auto", "pan", "resize", "future-mode")) {
            val enabled = roundTrip(Preferences(androidKeyboardMode = mode, androidKeyboardAlwaysVisible = true))
            assertEquals("resize", enabled.effectiveAndroidKeyboardMode)
            val disabled = roundTrip(enabled.copy(androidKeyboardAlwaysVisible = false))
            assertEquals(if (mode == "future-mode") "auto" else mode, disabled.effectiveAndroidKeyboardMode)
        }
        for (mode in listOf("boundary", "edit", "off", "future")) {
            val restored = roundTrip(Preferences(androidInputCorrection = mode, androidKeyboardOnTouch = false))
            assertEquals(if (mode == "future") "off" else mode, restored.effectiveAndroidInputCorrection)
        }
    }

    @Test fun languageChoiceSurvivesRestartAndRefreshesExistingLabels() {
        val status = CloudSyncStatus()
        val previous = I18n.language
        try {
            I18n.configure("en", "ko")
            assertEquals("Disconnected", t(status.message))
            I18n.configure("ko", "en")
            assertEquals("연결 안 됨", t(status.message))
        } finally { I18n.configure(previous.code, "") }
        for (choice in listOf("ko", "en", "system", "future-language")) {
            roundTrip(Preferences(language = choice))
        }
    }

    @Test fun accentValidationFallbackContrastAndStoredChoice() {
        for (invalid in listOf("null", "42", "[]", """{"mode":"unknown","customColor":"#123456"}""",
            """{"mode":"custom","customColor":"#ZZ1234"}""", """{"mode":42}""")) {
            directory.resolve("settings.json").writeText("""{"preferences":{"fontSize":20,"accent":$invalid}}""")
            val restored = repository.read().preferences
            assertEquals(AccentSettings(), restored.accent)
            assertEquals(20, restored.fontSize)
        }
        assertEquals("#ABC123", normalizeAccentHex(" #aBc123 "))
        listOf("123456", "#123", "#12345678", "#abcdeg", "#é0000").forEach { assertNull(normalizeAccentHex(it)) }
        for (mode in listOf("custom", "system", "default")) {
            roundTrip(Preferences(accent = AccentSettings(mode, "#E6BB24")))
        }
        for (dark in listOf(false, true)) {
            assertEquals(if (dark) 0x75aaff else 0x2468c9, AccentSettings().resolve(dark, null))
            assertEquals(0x123456, AccentSettings().resolve(dark, 0x123456))
            val bg = if (dark) 0x1e1f22 else 0xf7f7f8
            val panel = if (dark) 0x25262a else 0xeeeef0
            for (raw in accentPresets.map { parseAccentHex(it.second)!! } + listOf(0, 0xffffff, 0x777777)) {
                assertTrue(accentContrast(onAccentColor(raw), raw) >= 4.5)
                val selection = blendAccent(raw, bg, 0.22)
                val text = readableAccent(raw, listOf(bg, panel, selection))
                assertTrue(listOf(bg, panel, selection).all { accentContrast(text, it) >= 4.5 })
            }
        }
    }

    @Test fun agentStatusChoicesDefaultFillPartialAndSurviveRestart() {
        directory.resolve("settings.json").writeText("""{"preferences":{"agentStatus":{"cost":true,"statusBar":false,"future":1}}}""")
        val partial = repository.read().preferences.agentStatus
        assertEquals(AgentStatusSettings(cost = true, statusBar = false), partial)
        val custom = partial.copy(rightSidebar = false, cache = false, sidebarHeightPercent = 58)
        roundTrip(Preferences(agentStatus = custom))
    }

    @Test fun repositoryRestoresLocalChoicesAndMaximumSizeMacros() {
        assertEquals(LocalState(), repository.read())
        // A bad entry in an optional layout must not make the whole settings file unreadable.
        directory.resolve("settings.json").writeText("""{"preferences":{"fontSize":18,"androidSidebarOrder":{
            "manual":["sftp",null,"hosts"],"vibeLeft":["home",42,"files"],"vibeRight":false}}}""")
        val recovered = LocalRepository(directory).read().preferences
        assertEquals(18, recovered.fontSize)
        assertEquals(mapOf("manual" to listOf("sftp", "hosts"), "vibeLeft" to listOf("home", "files")),
            recovered.androidSidebarOrder)
        roundTrip(recovered)
        val preferences = Preferences(
            keepConnectionsInBackground = false, showAllHierarchy = true,
            terminalFontFamily = "JetBrains Mono", desktopPowerSaving = "off",
            desktopTmuxBufferClipboard = true, linuxWindowDecorations = "always", desktopSftpOpenLimitMb = 12u,
            terminalScrollAssist = "on", smoothTerminalTransitions = true,
            mobilePaneToolbarVisible = false, mobileShortcutBarTwoRows = false, volumeKeysEnabled = true,
            androidSidebarOrder = mapOf("manual" to listOf("sftp", "hosts"), "vibeLeft" to listOf("home", "files")),
            volumeUp = VolumeBinding(VolumeAction.Macro, List(65536) { MacroStep.Key(TerminalKey.Enter) }),
            volumeDown = VolumeBinding(VolumeAction.Macro, listOf(MacroStep.Text("한".repeat(21845)), MacroStep.Key(TerminalKey.Enter))),
        )
        assertEquals("on", roundTrip(preferences).effectiveTerminalScrollAssist)
        assertEquals("auto", Preferences(terminalScrollAssist = "future").effectiveTerminalScrollAssist)
    }
}
