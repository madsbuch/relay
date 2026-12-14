package dk.madsbuch.relay.phone

import android.annotation.SuppressLint
import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import org.json.JSONArray
import java.util.Calendar

/**
 * The to-do notification: due check-ins, reminders and replies, in one silent notification that
 * stays until they're done.
 *
 * Relay hands over every open item with the time it falls due ([set]); this keeps them,
 * shows the ones that are due, and wakes itself when the next one falls due, at midnight
 * (to keep "today" and "overdue" right), after a reboot and if the notification is swiped away.
 */
internal object Agenda {
    private const val CHANNEL = "relay_agenda"
    private const val NOTIFICATION_ID = 7_001
    private const val PREFS = "relay_agenda"
    private const val KEY_ITEMS = "items"
    const val ACTION_REFRESH = "dk.madsbuch.relay.phone.AGENDA_REFRESH"
    private const val MAX_LINES = 7
    private const val DAY_MS = 24L * 60 * 60 * 1000

    private class Item(val title: String, val dueAt: Long, val kind: String)

    fun set(context: Context, itemsJson: String) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit().putString(KEY_ITEMS, itemsJson).apply()
        refresh(context)
    }

    private fun load(context: Context): List<Item> {
        val raw = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY_ITEMS, null)
            ?: return emptyList()
        return try {
            val array = JSONArray(raw)
            (0 until array.length()).map { i ->
                val o = array.getJSONObject(i)
                Item(o.optString("title"), o.optLong("dueAt"), o.optString("kind"))
            }
        } catch (_: Exception) {
            emptyList()
        }
    }

    @SuppressLint("MissingPermission")
    fun refresh(context: Context) {
        val now = System.currentTimeMillis()
        val items = load(context)
        val due = items.filter { it.dueAt <= now }.sortedBy { it.dueAt }
        val manager = NotificationManagerCompat.from(context)

        if (due.isEmpty() || !Notifier.canNotify(context)) {
            manager.cancel(NOTIFICATION_ID)
        } else {
            ensureChannel(context)
            val startOfToday = startOfDay(now)
            val lines = due.map { item ->
                // A reply is waiting, not overdue: its time is a few hours after they wrote.
                if (item.dueAt < startOfToday && item.kind != "reply") "${item.title} · overdue" else item.title
            }
            val checkins = due.count { it.kind == "checkin" }
            val replies = due.count { it.kind == "reply" }
            val reminders = due.size - checkins - replies
            val summary = listOfNotNull(
                checkins.takeIf { it > 0 }?.let { if (it == 1) "1 check-in" else "$it check-ins" },
                reminders.takeIf { it > 0 }?.let { if (it == 1) "1 reminder" else "$it reminders" },
                replies.takeIf { it > 0 }?.let { if (it == 1) "1 reply" else "$it replies" },
            ).joinToString(" · ")

            val style = NotificationCompat.InboxStyle().setBigContentTitle(summary)
            lines.take(MAX_LINES).forEach { style.addLine(it) }
            if (lines.size > MAX_LINES) style.setSummaryText("+${lines.size - MAX_LINES} more")

            val notification = NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.relay_ic_todo)
                .setContentTitle(summary)
                .setContentText(lines.joinToString(", "))
                .setStyle(style)
                .setPriority(NotificationCompat.PRIORITY_LOW)
                .setOngoing(true)
                .setSilent(true)
                .setOnlyAlertOnce(true)
                .setShowWhen(false)
                .setContentIntent(openApp(context))
                // Android 14+ lets ongoing notifications be swiped away: it comes back.
                .setDeleteIntent(refreshIntent(context, 1))
                .build()
            manager.notify(NOTIFICATION_ID, notification)
        }

        scheduleNext(context, items, now)
    }

    /** Wakes at the next due time or midnight, whichever is first. Inexact, no wake-up. */
    private fun scheduleNext(context: Context, items: List<Item>, now: Long) {
        val alarms = context.getSystemService(AlarmManager::class.java) ?: return
        val pending = refreshIntent(context, 0)
        val nextDue = items.map { it.dueAt }.filter { it > now }.minOrNull()
        val midnight = startOfDay(now) + DAY_MS + 60_000
        if (items.isEmpty()) {
            alarms.cancel(pending)
            return
        }
        val at = minOf(nextDue ?: midnight, midnight)
        alarms.setAndAllowWhileIdle(AlarmManager.RTC, at, pending)
    }

    private fun startOfDay(at: Long): Long = Calendar.getInstance().apply {
        timeInMillis = at
        set(Calendar.HOUR_OF_DAY, 0)
        set(Calendar.MINUTE, 0)
        set(Calendar.SECOND, 0)
        set(Calendar.MILLISECOND, 0)
    }.timeInMillis

    private fun refreshIntent(context: Context, requestCode: Int): PendingIntent =
        PendingIntent.getBroadcast(
            context,
            requestCode,
            Intent(context, AgendaReceiver::class.java).setAction(ACTION_REFRESH),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

    private fun openApp(context: Context): PendingIntent? {
        val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
        launch.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(
            context,
            NOTIFICATION_ID,
            launch,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }

    private fun ensureChannel(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = context.getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "To do", NotificationManager.IMPORTANCE_LOW).apply {
                    description = "Due check-ins and reminders, until they're done"
                    setSound(null, null)
                    enableVibration(false)
                    setShowBadge(false)
                },
            )
        }
    }
}

/** Refreshes the to-do notification: when an item falls due, at midnight, after a reboot. */
class AgendaReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        Agenda.refresh(context)
    }
}
