package dk.madsbuch.relay.phone

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri

/** Result of sending one part of a text: moves it from the outbox to sent or failed. */
class SmsStatusReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != SmsSender.ACTION_SENT) return
        SmsSender.onPartResult(intent.getIntExtra(SmsSender.EXTRA_SEND_ID, -1), resultCode)
        val uri = intent.getStringExtra(SmsSender.EXTRA_URI)?.let(Uri::parse)
        if (uri != null) {
            try {
                if (resultCode != Activity.RESULT_OK) {
                    SmsStore.markFailed(context, uri, resultCode)
                } else if (intent.getBooleanExtra(SmsSender.EXTRA_LAST_PART, true)) {
                    SmsStore.markSent(context, uri)
                }
            } catch (_: Exception) {
                // No longer the default SMS app: Android keeps the record.
            }
        }
        RelayEvents.smsChanged()
    }
}
