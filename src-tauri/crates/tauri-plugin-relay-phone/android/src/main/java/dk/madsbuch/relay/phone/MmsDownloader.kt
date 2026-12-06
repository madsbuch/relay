package dk.madsbuch.relay.phone

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.telephony.SmsManager
import androidx.core.content.FileProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.Collections
import java.util.concurrent.atomic.AtomicInteger

/**
 * Fetches picture and group messages (MMS) as the default SMS app: Android downloads the
 * message from the carrier into a file Relay shares with it, then Relay reads the file
 * ([MmsPdu]), stores the message ([MmsStore]), tells the carrier it arrived, and notifies.
 */
internal object MmsDownloader {
    const val ACTION_DOWNLOADED = "dk.madsbuch.relay.phone.MMS_DOWNLOADED"
    private const val EXTRA_FILE = "file"
    private const val EXTRA_TRANSACTION = "transaction"
    private const val EXTRA_LOCATION = "location"
    private const val EXTRA_FROM = "from"
    private const val EXTRA_SUBSCRIPTION = "subscription"
    private const val DIR = "relay-mms"
    private const val PHONE_PACKAGE = "com.android.phone"
    private const val STALE_MS = 24L * 60 * 60 * 1000

    private val requestCodes = AtomicInteger((System.currentTimeMillis() % 100_000).toInt())
    private val inFlight: MutableSet<String> = Collections.synchronizedSet(HashSet())

    private fun dir(context: Context): File = File(context.cacheDir, DIR).apply { mkdirs() }

    private fun shareUri(context: Context, file: File): Uri {
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.relay.share", file)
        context.grantUriPermission(
            PHONE_PACKAGE,
            uri,
            Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
        )
        return uri
    }

    fun start(context: Context, notification: MmsPdu.Notification, subscriptionId: Int) {
        if (!SmsStore.isDefaultSmsApp(context)) return
        val key = notification.transactionId.ifEmpty { notification.contentLocation }
        if (MmsStore.hasTransaction(context.contentResolver, key)) return
        if (!inFlight.add(key)) return
        cleanUp(context)

        val file = File(dir(context), "in-${System.nanoTime()}.pdu")
        try {
            file.createNewFile()
            val uri = shareUri(context, file)
            val intent = Intent(context, MmsDownloadReceiver::class.java)
                .setAction(ACTION_DOWNLOADED)
                .putExtra(EXTRA_FILE, file.absolutePath)
                .putExtra(EXTRA_TRANSACTION, key)
                .putExtra(EXTRA_LOCATION, notification.contentLocation)
                .putExtra(EXTRA_FROM, notification.from)
                .putExtra(EXTRA_SUBSCRIPTION, subscriptionId)
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
            val done = PendingIntent.getBroadcast(context, requestCodes.incrementAndGet(), intent, flags)
            SmsSender.managerFor(context, subscriptionId)
                .downloadMultimediaMessage(context, notification.contentLocation, uri, null, done)
        } catch (e: Exception) {
            inFlight.remove(key)
            file.delete()
            Notifier.showMmsFailed(context, notification.from, e.message ?: "Android refused to fetch it")
        }
    }

    /** Called by [MmsDownloadReceiver] once Android has fetched the message (or failed). */
    fun finish(context: Context, intent: Intent, resultCode: Int) {
        val file = intent.getStringExtra(EXTRA_FILE)?.let { File(it) } ?: return
        val key = intent.getStringExtra(EXTRA_TRANSACTION) ?: ""
        val from = intent.getStringExtra(EXTRA_FROM) ?: ""
        val subscriptionId = intent.getIntExtra(EXTRA_SUBSCRIPTION, -1)
        try {
            if (resultCode != Activity.RESULT_OK) {
                Notifier.showMmsFailed(context, from, describe(resultCode))
                return
            }
            val bytes = file.readBytes()
            val message = MmsPdu.parseRetrieveConf(bytes)
            if (MmsStore.hasTransaction(context.contentResolver, key)) return
            MmsStore.insertReceived(context, message, key, subscriptionId, bytes.size)
                ?: throw IllegalStateException("Android didn't store it")
            acknowledge(context, message.transactionId.ifEmpty { key }, subscriptionId)

            val sender = message.from.ifBlank { from }
            val text = message.parts.filter { it.isText }.joinToString("\n") { it.text().trim() }.trim()
            val photos = message.parts.count { it.isImage }
            val body = when {
                photos > 0 && text.isNotEmpty() -> "📷 $text"
                photos > 1 -> "📷 $photos photos"
                photos == 1 -> "📷 Photo"
                text.isNotEmpty() -> text
                else -> "Picture message"
            }
            Notifier.showIncoming(context, sender, body)
            RelayEvents.smsChanged()
        } catch (e: Exception) {
            Notifier.showMmsFailed(context, from, e.message ?: "it couldn't be read")
        } finally {
            file.delete()
            inFlight.remove(key)
        }
    }

    /**
     * Tells the carrier the message arrived (M-NotifyResp.ind, status Retrieved), so it
     * doesn't announce it again. Best effort.
     */
    private fun acknowledge(context: Context, transactionId: String, subscriptionId: Int) {
        if (transactionId.isEmpty()) return
        try {
            val out = ByteArrayOutputStream()
            out.write(0x8C); out.write(0x83) // Message type: notifyresp-ind
            out.write(0x98); MmsPdu.Build.text(out, transactionId) // Transaction id
            out.write(0x8D); out.write(0x92) // MMS version 1.2
            out.write(0x95); out.write(0x81) // Status: retrieved
            val file = File(dir(context), "ack-${System.nanoTime()}.pdu")
            file.writeBytes(out.toByteArray())
            SmsSender.managerFor(context, subscriptionId)
                .sendMultimediaMessage(context, shareUri(context, file), null, null, null)
        } catch (_: Exception) {
        }
    }

    /** Removes files of downloads and acknowledgements that are long done. */
    private fun cleanUp(context: Context) {
        val cutoff = System.currentTimeMillis() - STALE_MS
        dir(context).listFiles()?.forEach { if (it.lastModified() < cutoff) it.delete() }
    }

    private fun describe(code: Int): String = when (code) {
        SmsManager.MMS_ERROR_UNABLE_CONNECT_MMS -> "couldn't reach the carrier's picture message server"
        SmsManager.MMS_ERROR_HTTP_FAILURE -> "the carrier's server refused"
        SmsManager.MMS_ERROR_NO_DATA_NETWORK -> "no mobile data"
        SmsManager.MMS_ERROR_IO_ERROR -> "the download was interrupted"
        SmsManager.MMS_ERROR_RETRY -> "the carrier asked to try later"
        SmsManager.MMS_ERROR_CONFIGURATION_ERROR -> "this SIM isn't set up for picture messages"
        SmsManager.MMS_ERROR_INVALID_APN -> "the SIM's picture message settings (APN) are wrong"
        else -> "Android error $code"
    }
}

/** Receives the result of [MmsDownloader]'s downloads. Internal only. */
class MmsDownloadReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != MmsDownloader.ACTION_DOWNLOADED) return
        val code = resultCode
        val pending = goAsync()
        Thread {
            try {
                MmsDownloader.finish(context.applicationContext, intent, code)
            } finally {
                pending.finish()
            }
        }.start()
    }
}
