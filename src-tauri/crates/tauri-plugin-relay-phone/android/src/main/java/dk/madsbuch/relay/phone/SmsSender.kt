package dk.madsbuch.relay.phone

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.telephony.SmsManager
import java.util.concurrent.atomic.AtomicInteger

internal object SmsSender {
    const val ACTION_SENT = "dk.madsbuch.relay.phone.SMS_SENT"
    const val EXTRA_URI = "uri"
    const val EXTRA_LAST_PART = "lastPart"

    private val requestCodes = AtomicInteger((System.currentTimeMillis() % 100_000).toInt())

    private fun smsManager(context: Context): SmsManager =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            context.getSystemService(SmsManager::class.java)
        } else {
            @Suppress("DEPRECATION")
            SmsManager.getDefault()
        }

    /**
     * Sends a text. As the default SMS app Relay records it in the SMS store itself
     * (outbox, then sent or failed); otherwise Android records it.
     */
    fun send(context: Context, to: String, body: String) {
        val manager = smsManager(context)
        val parts = manager.divideMessage(body)
        val uri = if (SmsStore.isDefaultSmsApp(context)) SmsStore.insertOutgoing(context, to, body) else null

        val sentIntents = ArrayList<PendingIntent>(parts.size)
        for (i in parts.indices) {
            val intent = Intent(context, SmsStatusReceiver::class.java)
                .setAction(ACTION_SENT)
                .putExtra(EXTRA_URI, uri?.toString())
                .putExtra(EXTRA_LAST_PART, i == parts.size - 1)
            sentIntents.add(
                PendingIntent.getBroadcast(
                    context,
                    requestCodes.incrementAndGet(),
                    intent,
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                ),
            )
        }

        try {
            if (parts.size > 1) {
                manager.sendMultipartTextMessage(to, null, parts, sentIntents, null)
            } else {
                manager.sendTextMessage(to, null, body, sentIntents[0], null)
            }
        } catch (e: Exception) {
            uri?.let { SmsStore.markFailed(context, it, -1) }
            RelayEvents.smsChanged()
            throw e
        }
        RelayEvents.smsChanged()
    }
}
