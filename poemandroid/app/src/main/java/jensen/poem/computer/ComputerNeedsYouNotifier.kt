package jensen.poem.computer

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import jensen.poem.R
import jensen.poem.ui.MainActivity

/**
 * 电脑上有提问或权限请求在等手机时发一条系统通知(App 在后台、进程还活着时才有用;
 * 进程被系统冻结后收不到推送,没有前台服务就没法保证后台实时提醒)。
 * 只在"从没有到有"时提醒一次,不会每次轮询都响;处理掉之后自动撤掉。
 */
class ComputerNeedsYouNotifier(private val context: Context) {
    private val notified = HashSet<String>()

    /** [waiting] 是此刻在等的会话 id → 标题。新出现的发通知,不再等的撤掉。 */
    fun update(waiting: Map<String, String>) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val canPost = context.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        (notified - waiting.keys).forEach { nm.cancel(idOf(it)); notified.remove(it) }
        if (!canPost) return
        ensureChannel(nm)
        waiting.forEach { (id, title) ->
            if (!notified.add(id)) return@forEach
            val open = PendingIntent.getActivity(
                context, idOf(id), Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            nm.notify(
                idOf(id),
                Notification.Builder(context, CHANNEL)
                    .setSmallIcon(R.drawable.ic_notification)
                    .setContentTitle(context.getString(R.string.computer_needs_you))
                    .setContentText(title)
                    .setCategory(Notification.CATEGORY_MESSAGE)
                    .setAutoCancel(true)
                    .setContentIntent(open)
                    .build(),
            )
        }
    }

    private fun ensureChannel(nm: NotificationManager) {
        if (nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, context.getString(R.string.computer_needs_you), NotificationManager.IMPORTANCE_HIGH).apply { setShowBadge(true) },
            )
        }
    }

    private fun idOf(sessionId: String) = 5000 + (sessionId.hashCode() and 0x0fff)

    private companion object { const val CHANNEL = "computer_needs_you" }
}
