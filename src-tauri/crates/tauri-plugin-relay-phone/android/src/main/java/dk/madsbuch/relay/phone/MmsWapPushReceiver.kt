package dk.madsbuch.relay.phone

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.provider.Telephony.Sms
import android.telephony.SubscriptionManager

/**
 * Required of a default SMS app. A picture or group message (MMS) arrives as a WAP push
 * saying where to fetch it; Relay fetches it ([MmsDownloader]) and stores it.
 */
class MmsWapPushReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Sms.Intents.WAP_PUSH_DELIVER_ACTION) return
        val pdu = intent.getByteArrayExtra("data") ?: return
        val subscriptionId = intent.getIntExtra(
            "android.telephony.extra.SUBSCRIPTION_INDEX",
            intent.getIntExtra("subscription", SubscriptionManager.INVALID_SUBSCRIPTION_ID),
        )
        val notification = try {
            MmsPdu.parseNotification(pdu)
        } catch (_: Exception) {
            null
        } ?: return
        val pending = goAsync()
        Thread {
            try {
                MmsDownloader.start(context.applicationContext, notification, subscriptionId)
            } finally {
                pending.finish()
            }
        }.start()
    }
}
