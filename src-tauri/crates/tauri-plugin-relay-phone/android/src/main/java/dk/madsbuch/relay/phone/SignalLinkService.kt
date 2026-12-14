package dk.madsbuch.relay.phone

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

/**
 * Keeps Relay running while it links to Signal or WhatsApp. Linking holds a connection
 * open until the phone scans the code (Signal) or takes the pairing code (WhatsApp); you do
 * that in the other app, so Relay is in the background then, and Android freezes
 * background apps, which drops that connection.
 * A foreground service (with a quiet notification) keeps Relay awake for those minutes.
 */
class SignalLinkService : Service() {
    private val handler = Handler(Looper.getMainLooper())

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stop()
            return START_NOT_STICKY
        }
        ensureChannel(this)
        val open = packageManager.getLaunchIntentForPackage(packageName)?.let {
            PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        }
        val whatsapp = intent?.getStringExtra(EXTRA_APP) == "whatsapp"
        val notification = NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.relay_ic_message)
            .setContentTitle(if (whatsapp) "Linking WhatsApp" else "Linking Signal")
            .setContentText(
                if (whatsapp) {
                    "Enter Relay's code in WhatsApp: Linked devices → Link with phone number instead."
                } else {
                    "Scan the code in Signal: Settings → Linked devices."
                },
            )
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setOngoing(true)
            .setSilent(true)
            .setContentIntent(open)
            .build()
        try {
            ServiceCompat.startForeground(
                this,
                NOTIFICATION_ID,
                notification,
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0,
            )
        } catch (_: Exception) {
            // Not allowed right now (e.g. started from the background): link without it.
            stopSelf()
            return START_NOT_STICKY
        }
        // However linking ends, don't hold on longer than a code can take.
        handler.removeCallbacksAndMessages(null)
        handler.postDelayed({ stop() }, MAX_MS)
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        stop()
    }

    private fun stop() {
        handler.removeCallbacksAndMessages(null)
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    companion object {
        private const val CHANNEL = "relay_signal_link"
        private const val NOTIFICATION_ID = 7401
        private const val ACTION_STOP = "dk.madsbuch.relay.phone.SIGNAL_LINK_STOP"
        private const val EXTRA_APP = "dk.madsbuch.relay.phone.LINK_APP"
        private const val MAX_MS = 15L * 60 * 1000

        /** Starts or stops keeping Relay awake while [app] ("signal" or "whatsapp") links. */
        fun setActive(context: Context, active: Boolean, app: String = "signal") {
            val intent = Intent(context, SignalLinkService::class.java).putExtra(EXTRA_APP, app)
            try {
                if (active) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        context.startForegroundService(intent)
                    } else {
                        context.startService(intent)
                    }
                } else {
                    context.stopService(intent)
                }
            } catch (_: Exception) {
                // Background start refused: nothing to stop, or linking goes on without it.
            }
        }

        private fun ensureChannel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val manager = context.getSystemService(NotificationManager::class.java) ?: return
            if (manager.getNotificationChannel(CHANNEL) == null) {
                manager.createNotificationChannel(
                    NotificationChannel(CHANNEL, "Signal linking", NotificationManager.IMPORTANCE_LOW).apply {
                        setShowBadge(false)
                    },
                )
            }
        }
    }
}
