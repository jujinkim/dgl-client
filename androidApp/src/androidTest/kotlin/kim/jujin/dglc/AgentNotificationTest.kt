package kim.jujin.dglc

import android.Manifest
import android.app.NotificationManager
import android.content.ContextWrapper
import android.content.pm.PackageManager
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.core.app.ActivityScenario
import kim.jujin.dglc.RustAgentInbox
import kim.jujin.dglc.core.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class AgentNotificationTest {
    private val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    private fun event(id: String, agent: String = "Claude") = AgentEvent(id, 1, "server", "run", "parent", "$0", "@0", "%0", agent, "Approval", "PermissionRequest", System.currentTimeMillis())
    @Test fun nativeInboxDeduplicatesVisibleReadAndDoesNotResolveObservation() {
        val inbox = RustAgentInbox()
        try {
            for (agent in listOf("Claude", "Codex", "Agy", "Grok")) {
                val e = event("duplicate-$agent", agent)
                val snapshot = AgentSnapshot(server = "server", valid = true, observed_at = System.currentTimeMillis(), events = listOf(e))
                val sources = listOf("host" to snapshot, "host" to snapshot)
                val result = inbox.tick(sources, setOf("host:server:%0"), AgentNotificationSettings(os = true))
                val notice = result.recent.single { it.event.id == e.id }
                assertEquals(1, result.recent.count { it.event.id == e.id })
                assertTrue(notice.read)
                assertEquals(agent, notice.event.agent)
                assertEquals("Approval", notice.event.kind)
                assertTrue(result.deliver.isEmpty())
                assertEquals("Approval", snapshot.events.single().kind)
            }
        } finally { inbox.close() }
    }
    @Test fun channelPermissionAndClickIntentRetainOnlyEventId() {
        val context = instrumentation.targetContext
        val manager = context.getSystemService(NotificationManager::class.java)
        val notifications = AgentNotifications(context)
        val notice = AgentNotice("host", event("permission-test"))
        // A small icon must contain only a white foreground and transparent holes.
        for (size in listOf(24, 48)) {
            val drawable = context.getDrawable(R.drawable.ic_notification)!!
            val bitmap = android.graphics.Bitmap.createBitmap(size, size, android.graphics.Bitmap.Config.ARGB_8888)
            drawable.setBounds(0, 0, size, size); drawable.draw(android.graphics.Canvas(bitmap))
            val colors = IntArray(size * size)
            bitmap.getPixels(colors, 0, size, 0, 0, size, size)
            assertTrue(colors.any { android.graphics.Color.alpha(it) > 0 })
            assertTrue(colors.any { android.graphics.Color.alpha(it) == 0 })
            assertTrue(colors.all { android.graphics.Color.alpha(it) == 0 || it and 0xffffff == 0xffffff })
            assertEquals(0, android.graphics.Color.alpha(bitmap.getPixel(0, 0)))
            bitmap.recycle()
        }
        assertNotNull(manager.getNotificationChannel(AgentNotifications.CHANNEL))
        manager.cancelAll()
        // The adb harness revokes before instrumentation. Revoking our own process here kills
        // the runner. An IDE run with a prior grant can still exercise the app's admission check.
        val permission = Manifest.permission.POST_NOTIFICATIONS
        val denied = context.checkSelfPermission(permission) == PackageManager.PERMISSION_DENIED
        if (InstrumentationRegistry.getArguments().getString("dgl.notificationDenied") == "true") {
            assertTrue("The device must actually deny notifications before this test", denied)
        }
        val blocked = if (denied) notifications else AgentNotifications(object : ContextWrapper(context) {
            override fun checkSelfPermission(name: String) =
                if (name == permission) PackageManager.PERMISSION_DENIED else super.checkSelfPermission(name)
        })
        blocked.show(notice, emptyList())
        assertTrue(manager.activeNotifications.isEmpty())
        if (denied) instrumentation.uiAutomation.grantRuntimePermission(context.packageName, permission)
        assertEquals(PackageManager.PERMISSION_GRANTED, context.checkSelfPermission(permission))
        try {
            notifications.show(notice, emptyList())
            val deadline = System.currentTimeMillis() + 5000
            while (manager.activeNotifications.isEmpty() && System.currentTimeMillis() < deadline) Thread.sleep(50)
            val sent = manager.activeNotifications.single()
            assertEquals(AgentNotifications.CHANNEL, sent.notification.channelId)
            assertEquals(R.drawable.ic_notification, sent.notification.smallIcon.resId)
            assertNotNull(sent.notification.contentIntent)
            assertEquals(notice.key, sent.tag)
            assertEquals("Claude · host · $0 · %0", sent.notification.extras.getCharSequence("android.title").toString())
            assertEquals(agentMessage(notice.event.kind), sent.notification.extras.getCharSequence("android.text").toString())
            notifications.show(notice, emptyList())
            assertEquals(1, manager.activeNotifications.size)
            for (agent in listOf("Agy", "Grok")) {
                notifications.show(AgentNotice("host", event("permission-$agent", agent)), emptyList())
                val updateDeadline = System.currentTimeMillis() + 5000
                fun updated() = manager.activeNotifications.singleOrNull()?.notification?.extras?.getCharSequence("android.title")?.toString()?.startsWith(agentName(agent)) == true
                while (!updated() && System.currentTimeMillis() < updateDeadline) Thread.sleep(50)
                assertEquals(1, manager.activeNotifications.size)
                assertTrue("notification title must update for $agent", updated())
            }
            // Exercise the real PendingIntent and Activity callback. An expired
            // in-memory target must produce an explanation without connecting.
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                var launchIntent: android.content.Intent? = null
                scenario.onActivity { launchIntent = it.intent; sent.notification.contentIntent.send() }
                instrumentation.waitForIdleSync()
                var delivered = false
                val clickDeadline = System.currentTimeMillis() + 5000
                while (!delivered && System.currentTimeMillis() < clickDeadline) {
                    scenario.onActivity { activity ->
                        val model = (activity.application as DglApplication).connections().app
                        delivered = model.agentNavigationError.value == t("agent.target_closed_cannot_navigate")
                        assertTrue(model.connections.value.isEmpty())
                    }
                    if (!delivered) Thread.sleep(50)
                }
                assertTrue("notification click must report a missing target", delivered)
                // onNewIntent replaces the Activity's intent. Restore the launch
                // identity so ActivityScenario can match its teardown callbacks.
                scenario.onActivity {
                    it.intent = launchIntent
                    (it.application as DglApplication).connections().app.agentNavigationError.value = null
                }
                instrumentation.waitForIdleSync()
            }
        } finally { manager.cancelAll() }
    }
}
