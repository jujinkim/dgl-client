package kim.jujin.dglc

import kim.jujin.dglc.core.*
import kim.jujin.dglc.storage.LocalRepository
import java.nio.file.Files
import kotlin.test.*

class PreferencesTest {
    @Test fun alwaysVisibleKeyboardPreservesModeAndSurvivesRestart() {
        val directory = Files.createTempDirectory("dgl-always-keyboard-").toFile()
        try {
            directory.resolve("settings.json").writeText("""{"preferences":{"androidKeyboardMode":"pan"}}""")
            val repository = LocalRepository(directory)
            assertFalse(repository.read().preferences.androidKeyboardAlwaysVisible)
            for (mode in listOf("auto", "pan", "resize", "future-mode")) {
                val original = Preferences(androidKeyboardMode = mode)
                val enabled = LocalState(preferences = original.copy(androidKeyboardAlwaysVisible = true))
                repository.save(enabled)
                val restored = LocalRepository(directory).read()
                assertEquals(enabled, restored)
                assertEquals("resize", restored.preferences.effectiveAndroidKeyboardMode)
                assertEquals(mode, restored.preferences.androidKeyboardMode)
                val disabled = restored.copy(preferences = restored.preferences.copy(androidKeyboardAlwaysVisible = false))
                repository.save(disabled)
                assertEquals(original.effectiveAndroidKeyboardMode, repository.read().preferences.effectiveAndroidKeyboardMode)
            }
        } finally { directory.deleteRecursively() }
    }
    @Test fun androidKeyboardModesSurviveRestartAndLegacyUnknownUseAuto() {
        val directory = Files.createTempDirectory("dgl-keyboard-").toFile()
        try {
            directory.resolve("settings.json").writeText("""{"preferences":{"fontSize":19}}""")
            val repository = LocalRepository(directory)
            assertEquals("auto", repository.read().preferences.effectiveAndroidKeyboardMode)
            for (mode in listOf("auto", "pan", "resize", "future-mode")) {
                val state = repository.read().let { it.copy(preferences = it.preferences.copy(androidKeyboardMode = mode)) }
                repository.save(state)
                val restored = LocalRepository(directory).read()
                assertEquals(state, restored)
                assertEquals(if (mode == "future-mode") "auto" else mode, restored.preferences.effectiveAndroidKeyboardMode)
            }
            assertEquals("off", repository.read().preferences.effectiveAndroidInputCorrection)
            for (mode in listOf("boundary", "edit", "off", "future")) {
                val preferences = repository.read().preferences.copy(androidInputCorrection = mode)
                repository.save(LocalState(preferences = preferences))
                val restored = LocalRepository(directory).read().preferences
                assertEquals(mode, restored.androidInputCorrection)
                assertEquals(if (mode == "future") "off" else mode, restored.effectiveAndroidInputCorrection)
            }
            // Tapping the terminal opens the keyboard unless turned off; the choice survives a restart.
            assertTrue(repository.read().preferences.androidKeyboardOnTouch)
            val tapOff = repository.read().let { it.copy(preferences = it.preferences.copy(androidKeyboardOnTouch = false)) }
            repository.save(tapOff)
            assertEquals(tapOff, LocalRepository(directory).read())
        } finally { directory.deleteRecursively() }
    }
    @Test fun languageChoiceSurvivesRestartAndLegacySettingsUseSystem() {
        val status = CloudSyncStatus()
        val previous = I18n.language
        try {
            I18n.configure("en", "ko")
            assertEquals("Disconnected", t(status.message))
            I18n.configure("ko", "en")
            assertEquals("연결 안 됨", t(status.message))
        } finally { I18n.configure(previous.code, "") }
        val directory = Files.createTempDirectory("dgl-language-").toFile()
        try {
            directory.resolve("settings.json").writeText("""{"preferences":{"fontSize":19}}""")
            val repository = LocalRepository(directory)
            assertEquals("system", repository.read().preferences.language)
            for (choice in listOf("ko", "en", "system", "future-language")) {
                val state = repository.read().let { it.copy(preferences = it.preferences.copy(language = choice)) }
                repository.save(state)
                assertEquals(state, LocalRepository(directory).read())
            }
        } finally { directory.deleteRecursively() }
    }
    @Test fun accentValidationFallbackContrastAndStoredChoice() {
        val directory = Files.createTempDirectory("dgl-accent-").toFile()
        try {
            val repository = LocalRepository(directory)
            for (invalid in listOf("null", "42", "[]", """{"mode":"unknown","customColor":"#123456"}""",
                """{"mode":"custom","customColor":"#ZZ1234"}""", """{"mode":42}""")) {
                directory.resolve("settings.json").writeText("""{"preferences":{"fontSize":20,"accent":$invalid}}""")
                assertEquals(AccentSettings(), repository.read().preferences.accent)
                assertEquals(20, repository.read().preferences.fontSize)
            }
            assertEquals("#ABC123", normalizeAccentHex(" #aBc123 "))
            listOf("123456", "#123", "#12345678", "#abcdeg", "#é0000").forEach { assertNull(normalizeAccentHex(it)) }
            for (mode in listOf("custom", "system", "default")) {
                val choice = AccentSettings(mode, "#E6BB24")
                val state = LocalState(preferences = Preferences(accent = choice))
                repository.save(state)
                assertEquals(state, repository.read())
                assertEquals("#E6BB24", repository.read().preferences.accent.customColor)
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
        } finally { directory.deleteRecursively() }
    }
    @Test fun agentStatusChoicesDefaultFillPartialAndSurviveRestart() {
        val directory = Files.createTempDirectory("dgl-agent-status-").toFile()
        try {
            directory.resolve("settings.json").writeText("""{"preferences":{"fontSize":19}}""")
            val repository = LocalRepository(directory)
            val legacy = repository.read().preferences.agentStatus
            assertEquals(AgentStatusSettings(), legacy)
            assertTrue(legacy.statusBar && legacy.sidebar && legacy.breakdown && legacy.effort)
            assertFalse(legacy.cost)
            directory.resolve("settings.json").writeText("""{"preferences":{"agentStatus":{"cost":true,"statusBar":false,"future":1}}}""")
            val partial = repository.read().preferences.agentStatus
            assertEquals(AgentStatusSettings(cost = true, statusBar = false), partial)
            val state = repository.read().let { it.copy(preferences = it.preferences.copy(agentStatus = partial.copy(sidebar = false, cache = false, sidebarHeightPercent = 58))) }
            repository.save(state)
            assertEquals(state, LocalRepository(directory).read())
        } finally { directory.deleteRecursively() }
    }
    @Test fun repositoryRestoresMacrosAndLegacySettings() {
        val directory = Files.createTempDirectory("dgl-preferences-").toFile()
        try {
            assertTrue(LocalRepository(directory).read().preferences.mobileShortcutBarTwoRows)
            directory.resolve("settings.json").writeText("""{"preferences":{"fontSize":19}}""")
            val legacy = LocalRepository(directory).read()
            assertEquals(Preferences(fontSize = 19), legacy.preferences)
            assertTrue(legacy.preferences.mobilePaneToolbarVisible)
            assertTrue(legacy.preferences.mobileShortcutBarTwoRows)
            assertTrue(legacy.preferences.keepConnectionsInBackground)
            assertFalse(legacy.preferences.showAllHierarchy)
            assertEquals("", legacy.preferences.terminalFontFamily)
            assertEquals("system", legacy.preferences.desktopPowerSaving)
            assertEquals("auto", legacy.preferences.linuxWindowDecorations)
            assertFalse(legacy.preferences.desktopTmuxBufferClipboard)
            assertEquals(5u, legacy.preferences.desktopSftpOpenLimitMb)
            assertEquals("auto", legacy.preferences.terminalScrollAssist)
            assertEquals("auto", legacy.preferences.copy(terminalScrollAssist = "future").effectiveTerminalScrollAssist)
            val state = legacy.copy(preferences = legacy.preferences.copy(keepConnectionsInBackground = false, showAllHierarchy = true, terminalFontFamily = "JetBrains Mono", desktopPowerSaving = "off", desktopTmuxBufferClipboard = true, terminalScrollAssist = "on", volumeKeysEnabled = true, smoothTerminalTransitions = true, mobilePaneToolbarVisible = false, mobileShortcutBarTwoRows = false,
                linuxWindowDecorations = "always",
                desktopSftpOpenLimitMb = 12u,
                volumeUp = VolumeBinding(VolumeAction.Macro, List(65536) { MacroStep.Key(TerminalKey.Enter) }),
                volumeDown = VolumeBinding(VolumeAction.Macro, listOf(MacroStep.Text("한".repeat(21845)), MacroStep.Key(TerminalKey.Enter)))))
            LocalRepository(directory).save(state)
            assertEquals(state, LocalRepository(directory).read())
        } finally { directory.deleteRecursively() }
    }
}
