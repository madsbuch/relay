package dk.madsbuch.relay.phone

import android.Manifest
import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.ContactsContract.PhoneLookup
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat

internal object Notifier {
    private const val CHANNEL_MESSAGES = "relay_messages"
    private const val TAG_SMS = "relay_sms"
    private const val ID_MMS = 1

    fun canNotify(context: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    /** One notification per sender, so it can be cleared when their conversation is read. */
    fun idFor(address: String): Int {
        val digits = address.filter { it.isDigit() }
        return if (digits.length >= 5) digits.takeLast(7).hashCode() else address.lowercase().hashCode()
    }

    private fun ensureChannel(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = context.getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(CHANNEL_MESSAGES) == null) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL_MESSAGES, "Messages", NotificationManager.IMPORTANCE_HIGH)
                    .apply { description = "New text messages" },
            )
        }
    }

    private fun contactName(context: Context, address: String): String? = try {
        val uri = Uri.withAppendedPath(PhoneLookup.CONTENT_FILTER_URI, Uri.encode(address))
        context.contentResolver.query(uri, arrayOf(PhoneLookup.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
    } catch (_: Exception) {
        null
    }

    private fun openApp(context: Context, address: String?, requestCode: Int): PendingIntent? {
        val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
        launch.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        if (address != null) launch.putExtra(RelayEvents.EXTRA_OPEN_ADDRESS, address)
        return PendingIntent.getActivity(
            context,
            requestCode,
            launch,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }

    @SuppressLint("MissingPermission")
    fun showIncoming(context: Context, address: String, body: String) {
        if (!canNotify(context)) return
        ensureChannel(context)
        val id = idFor(address)
        val notification = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.relay_ic_message)
            .setContentTitle(contactName(context, address) ?: address)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .setContentIntent(openApp(context, address, id))
            .build()
        NotificationManagerCompat.from(context).notify(TAG_SMS, id, notification)
    }

    /** A picture message Relay was told about but couldn't fetch. */
    @SuppressLint("MissingPermission")
    fun showMmsFailed(context: Context, from: String, reason: String) {
        if (!canNotify(context)) return
        ensureChannel(context)
        val who = if (from.isBlank()) "someone" else (contactName(context, from) ?: from)
        val text = "A picture message from $who couldn't be downloaded: $reason. " +
            "Check that mobile data is on; the sender can send it again."
        val notification = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.relay_ic_message)
            .setContentTitle("Picture message not received")
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setAutoCancel(true)
            .setContentIntent(openApp(context, from.ifBlank { null }, ID_MMS))
            .build()
        NotificationManagerCompat.from(context).notify(TAG_SMS, ID_MMS, notification)
    }

    fun cancelFor(context: Context, addresses: List<String>) {
        val manager = NotificationManagerCompat.from(context)
        for (address in addresses) manager.cancel(TAG_SMS, idFor(address))
    }
}
