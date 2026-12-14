package dk.madsbuch.relay.phone

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.provider.Telephony.Mms
import android.telephony.SmsManager
import androidx.core.content.FileProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Sends picture messages (MMS): staged files ([Attachments]) and an optional text, to one
 * number. Pictures are shrunk to fit the carrier's size limit; other files go as they are,
 * if they fit. As default SMS app Relay records the message itself (outbox, then sent or
 * failed); otherwise Android records it.
 */
internal object MmsSender {
    const val ACTION_SENT = "dk.madsbuch.relay.phone.MMS_SENT"
    private const val EXTRA_URI = "uri"
    private const val EXTRA_FILE = "file"
    private const val EXTRA_SEND_ID = "sendId"
    private const val DIR = "relay-mms"
    private const val PHONE_PACKAGE = "com.android.phone"

    /** MMS travel over mobile data and take longer than texts. */
    private const val RESULT_TIMEOUT_SECONDS = 120L

    /** Carriers that don't say take at least this. */
    private const val DEFAULT_MAX_BYTES = 300 * 1024

    /** Room for headers, the layout and the text. */
    private const val OVERHEAD_BYTES = 8 * 1024

    private val requestCodes = AtomicInteger((System.currentTimeMillis() % 100_000).toInt() + 50_000)
    private val sendIds = AtomicInteger(1)
    private val pending = ConcurrentHashMap<Int, Outcome>()

    private class Outcome {
        val done = CountDownLatch(1)
        @Volatile var code: Int = Activity.RESULT_OK
    }

    /** Returns false if Android hasn't reported back in time: it may still go out. */
    fun send(context: Context, recipient: String, body: String, attachmentIds: List<String>): Boolean {
        val to = Channels.plainNumber(recipient)
        val staged = attachmentIds.map {
            Attachments.find(context, it) ?: throw SmsSender.SendFailed("An attachment is gone; attach it again")
        }
        val subscriptionId = SmsSender.smsSubscription(context, to)
        val manager = SmsSender.managerFor(context, subscriptionId)
        val maxBytes = maxMessageBytes(manager)

        val parts = buildParts(staged, body.trim(), maxBytes)
        val transactionId = "T" + java.lang.Long.toHexString(System.currentTimeMillis()) +
            Integer.toHexString(sendIds.get())
        val pdu = MmsPdu.composeSendReq(transactionId, listOf(to), parts)
        if (pdu.size > maxBytes) {
            throw SmsSender.SendFailed(
                "Too large for a picture message (${Attachments.sizeLabel(pdu.size.toLong())}; " +
                    "this carrier takes ${Attachments.sizeLabel(maxBytes.toLong())})",
            )
        }

        val uri = if (SmsStore.isDefaultSmsApp(context)) {
            MmsStore.insertOutgoing(context, listOf(to), parts, transactionId, subscriptionId, pdu.size)
        } else {
            null
        }
        RelayEvents.smsChanged()

        val dir = File(context.cacheDir, DIR).apply { mkdirs() }
        val file = File(dir, "out-${System.nanoTime()}.pdu")
        file.writeBytes(pdu)
        val contentUri = FileProvider.getUriForFile(context, "${context.packageName}.relay.share", file)
        context.grantUriPermission(PHONE_PACKAGE, contentUri, Intent.FLAG_GRANT_READ_URI_PERMISSION)

        val sendId = sendIds.getAndIncrement()
        val outcome = Outcome()
        pending[sendId] = outcome
        val intent = Intent(context, MmsSentReceiver::class.java)
            .setAction(ACTION_SENT)
            .putExtra(EXTRA_URI, uri?.toString())
            .putExtra(EXTRA_FILE, file.absolutePath)
            .putExtra(EXTRA_SEND_ID, sendId)
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or
            (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
        val sent = PendingIntent.getBroadcast(context, requestCodes.incrementAndGet(), intent, flags)

        try {
            try {
                manager.sendMultimediaMessage(context, contentUri, null, null, sent)
            } catch (e: Exception) {
                uri?.let { MmsStore.setBox(context, it, Mms.MESSAGE_BOX_FAILED) }
                file.delete()
                throw SmsSender.SendFailed(e.message ?: e.javaClass.simpleName)
            } finally {
                RelayEvents.smsChanged()
            }
            if (!outcome.done.await(RESULT_TIMEOUT_SECONDS, TimeUnit.SECONDS)) return false
            if (outcome.code != Activity.RESULT_OK) throw SmsSender.SendFailed(describe(outcome.code))
            attachmentIds.forEach { Attachments.remove(context, it) }
            return true
        } finally {
            pending.remove(sendId)
        }
    }

    /** Called by [MmsSentReceiver]. */
    fun onResult(context: Context, intent: Intent, code: Int) {
        intent.getStringExtra(EXTRA_FILE)?.let { File(it).delete() }
        intent.getStringExtra(EXTRA_URI)?.let { uri ->
            MmsStore.setBox(context, Uri.parse(uri), if (code == Activity.RESULT_OK) Mms.MESSAGE_BOX_SENT else Mms.MESSAGE_BOX_FAILED)
        }
        RelayEvents.smsChanged()
        pending[intent.getIntExtra(EXTRA_SEND_ID, -1)]?.let {
            it.code = code
            it.done.countDown()
        }
    }

    private fun maxMessageBytes(manager: SmsManager): Int = try {
        manager.carrierConfigValues.getInt(SmsManager.MMS_CONFIG_MAX_MESSAGE_SIZE, DEFAULT_MAX_BYTES)
            .takeIf { it > 0 } ?: DEFAULT_MAX_BYTES
    } catch (_: Exception) {
        DEFAULT_MAX_BYTES
    }

    private fun buildParts(staged: List<Attachments.Staged>, body: String, maxBytes: Int): List<MmsPdu.Part> {
        val parts = ArrayList<MmsPdu.Part>()
        // Files that aren't re-encoded first, so pictures share what's left.
        val fixed = staged.filter { !it.isImage || it.mime == "image/gif" }
        val pictures = staged.filter { it.isImage && it.mime != "image/gif" }
        var used = OVERHEAD_BYTES + body.toByteArray().size
        staged.forEachIndexed { index, file ->
            if (file !in fixed) return@forEachIndexed
            val data = file.file.readBytes()
            used += data.size
            parts.add(part(file.mime, file.name, "file$index", data))
        }
        if (used > maxBytes) {
            throw SmsSender.SendFailed(
                "Too large for a picture message: this carrier takes ${Attachments.sizeLabel(maxBytes.toLong())}",
            )
        }
        if (pictures.isNotEmpty()) {
            val budget = (maxBytes - used) / pictures.size
            pictures.forEachIndexed { index, picture ->
                val jpeg = shrink(picture.file, budget)
                    ?: throw SmsSender.SendFailed("${picture.name} couldn't be made small enough to send")
                val name = picture.name.substringBeforeLast('.').ifBlank { "image$index" } + ".jpg"
                parts.add(part("image/jpeg", name, "image$index", jpeg))
            }
        }
        if (body.isNotEmpty()) {
            parts.add(MmsPdu.Part("text/plain", "", "text0", "text0.txt", MmsPdu.CHARSET_UTF8, body.toByteArray()))
        }
        return parts
    }

    private fun part(mime: String, name: String, id: String, data: ByteArray): MmsPdu.Part {
        // Content locations are plain names: phones match them against the layout.
        val safe = name.replace(Regex("[^A-Za-z0-9._-]"), "_").take(60).ifBlank { id }
        return MmsPdu.Part(mime, safe, id, safe, 0, data)
    }

    /** A JPEG of the picture within [budget] bytes: lower quality first, then smaller. */
    private fun shrink(file: File, budget: Int): ByteArray? {
        var px = 1600
        while (px >= 240) {
            val bitmap = try {
                Attachments.decodeScaled(file, px)
            } catch (_: Exception) {
                null
            } ?: return null
            try {
                for (quality in intArrayOf(85, 75, 65, 55)) {
                    val out = ByteArrayOutputStream()
                    bitmap.compress(Bitmap.CompressFormat.JPEG, quality, out)
                    if (out.size() <= budget) return out.toByteArray()
                }
            } finally {
                bitmap.recycle()
            }
            px = px * 3 / 4
        }
        return null
    }

    private fun describe(code: Int): String = when (code) {
        SmsManager.MMS_ERROR_UNABLE_CONNECT_MMS -> "Couldn't reach the carrier's picture message server"
        SmsManager.MMS_ERROR_HTTP_FAILURE -> "The carrier's server refused it"
        SmsManager.MMS_ERROR_NO_DATA_NETWORK -> "Picture messages need mobile data, which is off or unavailable"
        SmsManager.MMS_ERROR_IO_ERROR -> "The upload was interrupted"
        SmsManager.MMS_ERROR_RETRY -> "The carrier asked to try again later"
        SmsManager.MMS_ERROR_CONFIGURATION_ERROR -> "This SIM isn't set up for picture messages"
        SmsManager.MMS_ERROR_INVALID_APN -> "The SIM's picture message settings (APN) are wrong"
        else -> "The picture message wasn't sent (Android error $code)"
    }
}

/** Sent/failed results for picture messages Relay sends. Internal only. */
class MmsSentReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != MmsSender.ACTION_SENT) return
        val code = resultCode
        val pendingResult = goAsync()
        Thread {
            try {
                MmsSender.onResult(context.applicationContext, intent, code)
            } finally {
                pendingResult.finish()
            }
        }.start()
    }
}
