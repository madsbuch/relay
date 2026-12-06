package dk.madsbuch.relay.phone

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.provider.Telephony.Sms

/**
 * Incoming texts when Relay is the default SMS app. Android then delivers them only
 * here, and no longer stores them itself.
 */
class SmsDeliverReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Sms.Intents.SMS_DELIVER_ACTION) return
        val parts = Sms.Intents.getMessagesFromIntent(intent)
        if (parts.isNullOrEmpty()) return
        val subscriptionId = intent.getIntExtra("subscription", -1)
        val pending = goAsync()
        Thread {
            try {
                SmsStore.insertIncoming(context, parts, subscriptionId)
                val address = parts[0].displayOriginatingAddress ?: parts[0].originatingAddress ?: ""
                val body = parts.joinToString("") { it.displayMessageBody ?: it.messageBody ?: "" }
                Notifier.showIncoming(context, address, body)
                RelayEvents.smsChanged()
            } finally {
                pending.finish()
            }
        }.start()
    }
}
