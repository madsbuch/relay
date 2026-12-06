package dk.madsbuch.relay.phone

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.provider.Telephony.Sms

/**
 * Required of a default SMS app. Relay can't download picture or group messages (MMS)
 * yet, so it says one arrived instead of dropping it silently.
 */
class MmsWapPushReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Sms.Intents.WAP_PUSH_DELIVER_ACTION) return
        Notifier.showMmsUnsupported(context)
    }
}
