package dk.madsbuch.relay.phone

import android.app.Service
import android.content.Intent
import android.os.IBinder
import android.telephony.TelephonyManager

/** "Reply with a message" when declining a call: sends the chosen text. */
class RespondViaMessageService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == TelephonyManager.ACTION_RESPOND_VIA_MESSAGE) {
            val to = Recipients.address(intent.data)
            val text = intent.getStringExtra(Intent.EXTRA_TEXT)
            if (!to.isNullOrEmpty() && !text.isNullOrEmpty()) {
                // Off the main thread: send() waits for the result, which arrives on it.
                Thread {
                    try {
                        SmsSender.send(this, to, text)
                    } catch (_: Exception) {
                        // Nothing to report to: the caller already moved on.
                    }
                    stopSelf(startId)
                }.start()
                return START_NOT_STICKY
            }
        }
        stopSelf(startId)
        return START_NOT_STICKY
    }
}
