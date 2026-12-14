package dk.madsbuch.relay.phone

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.provider.Telephony.Mms
import android.provider.Telephony.Threads
import android.util.Base64
import android.util.LruCache
import java.io.ByteArrayOutputStream

/**
 * Picture and group messages (MMS) in Android's message store: reading them for threads
 * and the conversation list, and storing the ones Relay downloads as default SMS app.
 *
 * MMS live apart from texts: a message row (`content://mms`, dates in seconds), its parts
 * (`content://mms/part`: text, images, the SMIL layout) and its addresses
 * (`content://mms/<id>/addr`).
 */
internal object MmsStore {
    private val PART_URI: Uri = Uri.parse("content://mms/part")
    private val CANONICAL_ADDRESSES: Uri = Uri.parse("content://mms-sms/canonical-addresses")
    private val SIMPLE_THREADS: Uri = Uri.parse("content://mms-sms/conversations?simple=true")

    /** Message types worth showing: sent (send-req) and received (retrieve-conf). */
    private const val TYPE_SEND_REQ = 128
    private const val TYPE_RETRIEVE_CONF = 132
    private const val ADDR_FROM = 137
    private const val ADDR_TO = 151
    private const val ADDR_CC = 130
    private const val CHARSET_UTF8 = 106

    /** Longest side of an image sent to the page. */
    private const val IMAGE_MAX_PX = 1280

    /** Encoded images, by part id: threads are reloaded often, decoding is slow. */
    private val images = object : LruCache<Long, String>(24 * 1024 * 1024) {
        override fun sizeOf(key: Long, value: String) = value.length
    }

    class Row(
        val id: Long,
        val threadId: Long,
        val atMs: Long,
        val box: Int,
        val read: Boolean,
    ) {
        val incoming get() = box == Mms.MESSAGE_BOX_INBOX
        val direction get() = if (incoming) "incoming" else "outgoing"
        val status
            get() = when (box) {
                Mms.MESSAGE_BOX_INBOX -> "received"
                Mms.MESSAGE_BOX_SENT -> "sent"
                Mms.MESSAGE_BOX_FAILED -> "failed"
                else -> "sending"
            }
    }

    class Content(val text: String, val imageParts: List<Long>)

    /**
     * MMS rows, newest first. [threadIds] null means every conversation; [beforeMs] pages
     * back in time. Drafts and undownloaded notifications are left out.
     */
    fun rows(resolver: ContentResolver, threadIds: Collection<Long>?, beforeMs: Long?, limit: Int): List<Row> {
        if (threadIds != null && threadIds.isEmpty()) return emptyList()
        val where = StringBuilder("${Mms.MESSAGE_TYPE} IN ($TYPE_SEND_REQ, $TYPE_RETRIEVE_CONF)")
        where.append(" AND ${Mms.MESSAGE_BOX} != ${Mms.MESSAGE_BOX_DRAFTS}")
        val args = ArrayList<String>()
        if (threadIds != null) {
            where.append(" AND ${Mms.THREAD_ID} IN (${threadIds.joinToString(",") { "?" }})")
            threadIds.forEach { args.add(it.toString()) }
        }
        if (beforeMs != null && beforeMs > 0) {
            // Dates are in seconds; round up, then filter exactly below.
            where.append(" AND ${Mms.DATE} <= ?")
            args.add(((beforeMs + 999) / 1000).toString())
        }
        val rows = ArrayList<Row>()
        try {
            resolver.query(
                Mms.CONTENT_URI,
                arrayOf(Mms._ID, Mms.THREAD_ID, Mms.DATE, Mms.MESSAGE_BOX, Mms.READ),
                where.toString(),
                args.toTypedArray(),
                "${Mms.DATE} DESC",
            )?.use { cursor ->
                while (cursor.moveToNext() && rows.size < limit) {
                    val at = cursor.getLong(2) * 1000
                    if (beforeMs != null && beforeMs > 0 && at >= beforeMs) continue
                    rows.add(Row(cursor.getLong(0), cursor.getLong(1), at, cursor.getInt(3), cursor.getInt(4) != 0))
                }
            }
        } catch (_: Exception) {
            // No MMS store on this device (or no access): texts only.
        }
        return rows
    }

    /** The text and image parts of a message. */
    fun content(resolver: ContentResolver, id: Long): Content {
        val texts = ArrayList<String>()
        val imageParts = ArrayList<Long>()
        try {
            resolver.query(
                PART_URI,
                arrayOf(Mms.Part._ID, Mms.Part.CONTENT_TYPE, Mms.Part.TEXT, Mms.Part._DATA),
                "${Mms.Part.MSG_ID} = ?",
                arrayOf(id.toString()),
                "${Mms.Part.SEQ} ASC, ${Mms.Part._ID} ASC",
            )?.use { cursor ->
                while (cursor.moveToNext()) {
                    val partId = cursor.getLong(0)
                    val type = (cursor.getString(1) ?: "").lowercase()
                    when {
                        type == "text/plain" -> {
                            val text = cursor.getString(2)
                                ?: if (cursor.getString(3) != null) readText(resolver, partId) else null
                            if (!text.isNullOrBlank()) texts.add(text.trim())
                        }
                        type.startsWith("image/") -> imageParts.add(partId)
                    }
                }
            }
        } catch (_: Exception) {
        }
        return Content(texts.joinToString("\n"), imageParts)
    }

    /** One line for the conversation list. */
    fun snippet(content: Content): String = when {
        content.text.isNotEmpty() && content.imageParts.isNotEmpty() -> "📷 ${content.text}"
        content.text.isNotEmpty() -> content.text
        content.imageParts.size > 1 -> "📷 ${content.imageParts.size} photos"
        content.imageParts.isNotEmpty() -> "📷 Photo"
        else -> "Picture message"
    }

    /** The other party: the sender of a received message, the first recipient of a sent one. */
    fun address(resolver: ContentResolver, id: Long, incoming: Boolean): String {
        val wanted = if (incoming) ADDR_FROM else ADDR_TO
        try {
            resolver.query(
                Uri.parse("content://mms/$id/addr"),
                arrayOf(Mms.Addr.ADDRESS, Mms.Addr.TYPE),
                null,
                null,
                null,
            )?.use { cursor ->
                while (cursor.moveToNext()) {
                    val address = cursor.getString(0) ?: continue
                    if (cursor.getInt(1) == wanted && address != "insert-address-token") return address
                }
            }
        } catch (_: Exception) {
        }
        return ""
    }

    /** An image part as a data URL, scaled down to [IMAGE_MAX_PX]. */
    fun imageDataUrl(resolver: ContentResolver, partId: Long): String? {
        images.get(partId)?.let { return it }
        val uri = Uri.parse("content://mms/part/$partId")
        val bitmap = try {
            decode(resolver, uri)
        } catch (_: Exception) {
            null
        } ?: return null
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.JPEG, 80, out)
        bitmap.recycle()
        val url = "data:image/jpeg;base64," + Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP)
        images.put(partId, url)
        return url
    }

    private fun decode(resolver: ContentResolver, uri: Uri): Bitmap? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            // Applies the camera's rotation, and takes the first frame of a GIF.
            val source = ImageDecoder.createSource(resolver, uri)
            return ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                val w = info.size.width
                val h = info.size.height
                val longest = maxOf(w, h)
                if (longest > IMAGE_MAX_PX) {
                    val scale = IMAGE_MAX_PX.toDouble() / longest
                    decoder.setTargetSize(maxOf(1, (w * scale).toInt()), maxOf(1, (h * scale).toInt()))
                }
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            }
        }
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= IMAGE_MAX_PX) sample *= 2
        val options = BitmapFactory.Options().apply { inSampleSize = sample }
        return resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, options) }
    }

    private fun readText(resolver: ContentResolver, partId: Long): String? = try {
        resolver.openInputStream(Uri.parse("content://mms/part/$partId"))?.use {
            String(it.readBytes(), Charsets.UTF_8)
        }
    } catch (_: Exception) {
        null
    }

    /**
     * Android's conversations with exactly one of [phones] (a person's numbers), so a
     * person's MMS are found even in a conversation with no texts.
     */
    fun threadIdsFor(resolver: ContentResolver, phones: List<String>): Set<Long> {
        val result = HashSet<Long>()
        try {
            val recipientIds = HashSet<String>()
            resolver.query(CANONICAL_ADDRESSES, arrayOf("_id", "address"), null, null, null)?.use { cursor ->
                while (cursor.moveToNext()) {
                    if (Channels.sameNumber(cursor.getString(1), phones)) recipientIds.add(cursor.getLong(0).toString())
                }
            }
            if (recipientIds.isEmpty()) return result
            resolver.query(SIMPLE_THREADS, arrayOf(Threads._ID, Threads.RECIPIENT_IDS), null, null, null)?.use { cursor ->
                while (cursor.moveToNext()) {
                    val ids = (cursor.getString(1) ?: "").trim()
                    if (ids in recipientIds) result.add(cursor.getLong(0))
                }
            }
        } catch (_: Exception) {
        }
        return result
    }

    /** Android's conversations with more than one other person (group texts). */
    fun groupThreadIds(resolver: ContentResolver): Set<Long> {
        val result = HashSet<Long>()
        try {
            resolver.query(SIMPLE_THREADS, arrayOf(Threads._ID, Threads.RECIPIENT_IDS), null, null, null)?.use { cursor ->
                while (cursor.moveToNext()) {
                    if ((cursor.getString(1) ?: "").trim().contains(' ')) result.add(cursor.getLong(0))
                }
            }
        } catch (_: Exception) {
        }
        return result
    }

    /** Marks a conversation's MMS read. Only takes effect for the default SMS app. */
    fun markRead(resolver: ContentResolver, threadIds: Collection<Long>): Int {
        if (threadIds.isEmpty()) return 0
        val values = ContentValues().apply {
            put(Mms.READ, 1)
            put(Mms.SEEN, 1)
        }
        return try {
            resolver.update(
                Mms.CONTENT_URI,
                values,
                "${Mms.THREAD_ID} IN (${threadIds.joinToString(",") { "?" }}) AND ${Mms.READ} = 0",
                threadIds.map { it.toString() }.toTypedArray(),
            )
        } catch (_: Exception) {
            0
        }
    }

    fun hasTransaction(resolver: ContentResolver, transactionId: String): Boolean = try {
        resolver.query(
            Mms.CONTENT_URI,
            arrayOf(Mms._ID),
            "${Mms.TRANSACTION_ID} = ? AND ${Mms.MESSAGE_TYPE} = $TYPE_RETRIEVE_CONF",
            arrayOf(transactionId),
            null,
        )?.use { it.count > 0 } ?: false
    } catch (_: Exception) {
        false
    }

    /**
     * Stores a downloaded message in the inbox, as the default SMS app must. Returns the
     * message's conversation, or null if Android refused it.
     */
    fun insertReceived(
        context: Context,
        message: MmsPdu.Message,
        transactionId: String,
        subscriptionId: Int,
        size: Int,
    ): Long? {
        val resolver = context.contentResolver
        val own = SmsSender.ownNumbers(context)
        val others = (message.to + message.cc)
            .filter { it.isNotBlank() && !Channels.sameNumber(it, own) }
        val recipients = LinkedHashSet<String>()
        if (message.from.isNotBlank()) recipients.add(message.from)
        // A group message: everyone but you. To you alone: just the sender.
        if (message.to.size + message.cc.size > 1) recipients.addAll(others)
        if (recipients.isEmpty()) recipients.add("Unknown")
        val threadId = Threads.getOrCreateThreadId(context, recipients)

        val now = System.currentTimeMillis() / 1000
        val sent = message.dateSeconds.takeIf { it > 0 } ?: now
        val values = ContentValues().apply {
            put(Mms.THREAD_ID, threadId)
            put(Mms.DATE, now)
            put(Mms.DATE_SENT, sent)
            put(Mms.MESSAGE_BOX, Mms.MESSAGE_BOX_INBOX)
            put(Mms.READ, 0)
            put(Mms.SEEN, 0)
            put(Mms.MESSAGE_TYPE, TYPE_RETRIEVE_CONF)
            put(Mms.MMS_VERSION, 0x12)
            put(Mms.MESSAGE_ID, message.messageId)
            put(Mms.TRANSACTION_ID, transactionId)
            put(Mms.CONTENT_TYPE, message.contentType)
            put(Mms.MESSAGE_SIZE, size)
            put(Mms.TEXT_ONLY, if (message.parts.all { it.isText || it.contentType.contains("smil") }) 1 else 0)
            if (message.subject.isNotEmpty()) {
                put(Mms.SUBJECT, message.subject)
                put(Mms.SUBJECT_CHARSET, CHARSET_UTF8)
            }
            if (subscriptionId >= 0) put(Mms.SUBSCRIPTION_ID, subscriptionId)
        }
        val uri = resolver.insert(Mms.Inbox.CONTENT_URI, values) ?: return null
        val id = uri.lastPathSegment?.toLongOrNull() ?: return null

        insertParts(resolver, id, message.parts)
        insertAddress(resolver, id, message.from, ADDR_FROM)
        message.to.forEach { insertAddress(resolver, id, it, ADDR_TO) }
        message.cc.forEach { insertAddress(resolver, id, it, ADDR_CC) }
        return threadId
    }

    private fun insertParts(resolver: ContentResolver, id: Long, parts: List<MmsPdu.Part>) {
        val partsUri = Uri.parse("content://mms/$id/part")
        parts.forEachIndexed { index, part ->
            val textual = part.isText || part.contentType.contains("smil")
            val partValues = ContentValues().apply {
                put(Mms.Part.MSG_ID, id)
                put(Mms.Part.SEQ, if (part.contentType.contains("smil")) -1 else index)
                put(Mms.Part.CONTENT_TYPE, part.contentType)
                put(Mms.Part.CONTENT_ID, "<${part.contentId.ifEmpty { "part$index" }}>")
                put(Mms.Part.CONTENT_LOCATION, part.contentLocation.ifEmpty { part.name.ifEmpty { "part$index" } })
                if (part.name.isNotEmpty()) put(Mms.Part.NAME, part.name)
                if (textual) {
                    put(Mms.Part.CHARSET, CHARSET_UTF8)
                    put(Mms.Part.TEXT, part.text())
                }
            }
            val partUri = resolver.insert(partsUri, partValues) ?: return@forEachIndexed
            if (!textual) {
                try {
                    resolver.openOutputStream(partUri)?.use { it.write(part.data) }
                } catch (_: Exception) {
                }
            }
        }
    }

    private fun insertAddress(resolver: ContentResolver, id: Long, address: String, type: Int) {
        if (address.isBlank()) return
        resolver.insert(
            Uri.parse("content://mms/$id/addr"),
            ContentValues().apply {
                put(Mms.Addr.MSG_ID, id)
                put(Mms.Addr.ADDRESS, address)
                put(Mms.Addr.TYPE, type)
                put(Mms.Addr.CHARSET, CHARSET_UTF8)
            },
        )
    }

    /** Records a message Relay is sending, in the outbox. Returns its uri. */
    fun insertOutgoing(
        context: Context,
        to: List<String>,
        parts: List<MmsPdu.Part>,
        transactionId: String,
        subscriptionId: Int,
        size: Int,
    ): Uri? {
        val resolver = context.contentResolver
        val threadId = Threads.getOrCreateThreadId(context, to.toSet())
        val values = ContentValues().apply {
            put(Mms.THREAD_ID, threadId)
            put(Mms.DATE, System.currentTimeMillis() / 1000)
            put(Mms.MESSAGE_BOX, Mms.MESSAGE_BOX_OUTBOX)
            put(Mms.READ, 1)
            put(Mms.SEEN, 1)
            put(Mms.MESSAGE_TYPE, TYPE_SEND_REQ)
            put(Mms.MMS_VERSION, 0x12)
            put(Mms.TRANSACTION_ID, transactionId)
            put(Mms.CONTENT_TYPE, "application/vnd.wap.multipart.related")
            put(Mms.MESSAGE_SIZE, size)
            put(Mms.TEXT_ONLY, if (parts.all { it.isText }) 1 else 0)
            if (subscriptionId >= 0) put(Mms.SUBSCRIPTION_ID, subscriptionId)
        }
        val uri = resolver.insert(Mms.Outbox.CONTENT_URI, values) ?: return null
        val id = uri.lastPathSegment?.toLongOrNull() ?: return null
        insertParts(resolver, id, parts)
        insertAddress(resolver, id, "insert-address-token", ADDR_FROM)
        to.forEach { insertAddress(resolver, id, it, ADDR_TO) }
        return uri
    }

    /** Moves a message Relay sent to the sent or failed box. */
    fun setBox(context: Context, uri: Uri, box: Int) {
        try {
            context.contentResolver.update(uri, ContentValues().apply { put(Mms.MESSAGE_BOX, box) }, null, null)
        } catch (_: Exception) {
        }
    }
}
