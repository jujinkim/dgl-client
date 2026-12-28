package kim.jujin.dglc

import kim.jujin.dglc.core.t
import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import kim.jujin.dglc.core.AgentNotice
import kim.jujin.dglc.core.HostProfile
import kim.jujin.dglc.core.agentMessage

/** Agent alerts use the process-owned connections; the SSH service owns maintenance. */
class AgentNotifications(private val context: Context) {
    companion object {
        const val CHANNEL = "agent-observations-v1"
        const val NOTICE = "dgl.agent.notice"
    }
    private val manager = context.getSystemService(NotificationManager::class.java)
    init { refreshLanguage() }
    fun refreshLanguage() {
        manager.createNotificationChannel(NotificationChannel(CHANNEL, t("agent.events_channel"), NotificationManager.IMPORTANCE_DEFAULT).apply {
            description = t("agent.notification_channel_description")
        })
    }
    fun show(notice: AgentNotice, connections: List<ClientConnection>, hosts: List<HostProfile> = emptyList()) {
        if (context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        if (!manager.areNotificationsEnabled()) return
        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            data = Uri.Builder().scheme("dgl-agent").authority("event").appendPath(notice.id).build()
            putExtra(NOTICE, notice.id)
        }
        val pending = PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val notification = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(notice.notificationTitle(connections, hosts))
            .setContentText(agentMessage(notice.event.kind)).setContentIntent(pending).setAutoCancel(true)
            // The next question of a chat can arrive while an answered one is still shown.
            .setOnlyAlertOnce(notice.chat == null).build()
        manager.notify(notice.key, 1, notification)
    }
}
