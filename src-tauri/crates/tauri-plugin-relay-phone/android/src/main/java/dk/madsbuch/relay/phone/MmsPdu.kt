package dk.madsbuch.relay.phone

import java.io.ByteArrayOutputStream
import java.nio.charset.Charset

/**
 * Reads the two MMS PDUs a default SMS app has to (OMA MMS 1.3 encapsulation, WSP encoding):
 * the notification that a message is waiting (M-Notification.ind, from the WAP push) and the
 * message itself once downloaded (M-Retrieve.conf). Plain Kotlin, so it can be unit-tested.
 */
object MmsPdu {
    const val TYPE_NOTIFICATION_IND = 0x82
    const val TYPE_RETRIEVE_CONF = 0x84

    class Notification(
        val transactionId: String,
        val contentLocation: String,
        val from: String,
        val subject: String,
        val size: Long,
    )

    class Part(
        val contentType: String,
        val name: String,
        val contentId: String,
        val contentLocation: String,
        val charset: Int,
        val data: ByteArray,
    ) {
        val isText get() = contentType.startsWith("text/plain")
        val isImage get() = contentType.startsWith("image/")
        fun text(): String = String(data, charsetFor(charset))
    }

    class Message(
        val messageType: Int,
        val transactionId: String,
        val messageId: String,
        val from: String,
        val to: List<String>,
        val cc: List<String>,
        val subject: String,
        val dateSeconds: Long,
        val contentType: String,
        val parts: List<Part>,
    )

    class Malformed(message: String) : Exception(message)

    fun parseNotification(pdu: ByteArray): Notification? {
        val headers = Reader(pdu).readHeaders(stopAtContentType = false)
        if (headers.messageType != TYPE_NOTIFICATION_IND) return null
        val location = headers.contentLocation.takeIf { it.isNotEmpty() } ?: return null
        return Notification(headers.transactionId, location, headers.from, headers.subject, headers.size)
    }

    fun parseRetrieveConf(pdu: ByteArray): Message {
        val message = parseMessage(pdu)
        if (message.messageType != TYPE_RETRIEVE_CONF) {
            throw Malformed("Not a retrieved message (type ${message.messageType})")
        }
        return message
    }

    /** Any message PDU with a body (retrieved or to send). */
    fun parseMessage(pdu: ByteArray): Message {
        val reader = Reader(pdu)
        val headers = reader.readHeaders(stopAtContentType = true)
        val parts = if (headers.contentType.contains("multipart")) {
            reader.readMultipart()
        } else {
            // A single-part message: the rest is the body.
            listOf(Part(headers.contentType, "", "", "", headers.charset, reader.rest()))
        }
        return Message(
            headers.messageType,
            headers.transactionId,
            headers.messageId,
            headers.from,
            headers.to,
            headers.cc,
            headers.subject,
            headers.date,
            headers.contentType,
            parts,
        )
    }

    /** "+4512345678/TYPE=PLMN" -> "+4512345678". */
    fun cleanAddress(raw: String): String = raw.substringBefore("/TYPE=").trim()

    private class Headers {
        var messageType = -1
        var transactionId = ""
        var messageId = ""
        var contentLocation = ""
        var from = ""
        val to = ArrayList<String>()
        val cc = ArrayList<String>()
        var subject = ""
        var date = 0L
        var size = 0L
        var contentType = ""
        var charset = 0
    }

    private class Reader(val bytes: ByteArray) {
        var pos = 0

        fun more() = pos < bytes.size
        fun peek(): Int = bytes[pos].toInt() and 0xFF
        fun byte(): Int {
            if (pos >= bytes.size) throw Malformed("Truncated PDU")
            return bytes[pos++].toInt() and 0xFF
        }

        fun rest(): ByteArray = bytes.copyOfRange(pos, bytes.size)

        fun uintvar(): Long {
            var value = 0L
            repeat(5) {
                val b = byte()
                value = (value shl 7) or (b and 0x7F).toLong()
                if (b and 0x80 == 0) return value
            }
            throw Malformed("Bad uintvar")
        }

        /** Value-length: a short length (0-30) or 31 followed by a uintvar. */
        fun valueLength(): Int {
            val b = byte()
            return when {
                b < 31 -> b
                b == 31 -> uintvar().toInt()
                else -> throw Malformed("Expected a value length")
            }
        }

        /** Text-string: up to NUL, with a leading quote (0x7F) or '"' dropped. */
        fun text(): String {
            if (more() && (peek() == 0x7F || peek() == 0x22)) pos++
            val start = pos
            while (more() && peek() != 0) pos++
            val s = String(bytes, start, pos - start, Charsets.UTF_8)
            if (more()) pos++ // NUL
            return s
        }

        /** Long-integer: a short length then big-endian bytes. */
        fun longInteger(): Long {
            val length = byte()
            if (length > 30) throw Malformed("Bad long integer")
            var value = 0L
            repeat(length) { value = (value shl 8) or byte().toLong() }
            return value
        }

        /** Integer-value: a short integer (high bit set) or a long integer. */
        fun integer(): Long = if (peek() and 0x80 != 0) (byte() and 0x7F).toLong() else longInteger()

        /** Encoded-string-value: a text string, or a length, a charset and a text string. */
        fun encodedString(): String {
            if (peek() >= 32) return text()
            val length = valueLength()
            val end = pos + length
            val charset = integer().toInt()
            if (more() && (peek() == 0x7F || peek() == 0x22)) pos++
            val start = pos
            var stop = start
            while (stop < end && bytes[stop].toInt() != 0) stop++
            pos = end
            return String(bytes, start, stop - start, charsetFor(charset))
        }

        /** Skips any header value, whatever its type. */
        fun skipValue() {
            val b = peek()
            when {
                b < 31 -> pos += 1 + b
                b == 31 -> { pos++; val n = uintvar().toInt(); pos += n }
                b < 128 -> text()
                else -> pos++
            }
        }

        fun readHeaders(stopAtContentType: Boolean): Headers {
            val h = Headers()
            while (more()) {
                val field = byte()
                if (field and 0x80 == 0) {
                    // An application header: a token name, then a text value.
                    pos--
                    text()
                    if (more()) skipValue()
                    continue
                }
                when (field and 0x7F) {
                    0x0C -> h.messageType = byte()
                    0x18 -> h.transactionId = text()
                    0x0B -> h.messageId = text()
                    0x03 -> h.contentLocation = text()
                    0x09 -> h.from = fromValue()
                    0x17 -> h.to.add(cleanAddress(encodedString()))
                    0x02 -> h.cc.add(cleanAddress(encodedString()))
                    0x16 -> h.subject = encodedString()
                    0x05 -> h.date = longInteger()
                    0x0E -> h.size = longInteger()
                    0x04 -> {
                        val type = contentType()
                        h.contentType = type.first
                        h.charset = type.second.charset
                        // In a message, the content type is the last header: the body follows.
                        if (stopAtContentType) return h
                    }
                    else -> skipValue()
                }
            }
            return h
        }

        /** From: a length, then "address present" (0x80) and the address, or 0x81 (none). */
        private fun fromValue(): String {
            val length = valueLength()
            val end = pos + length
            val token = byte()
            val address = if (token == 0x80) cleanAddress(encodedString()) else ""
            pos = end
            return address
        }

        class Params(var charset: Int = 0, var name: String = "")

        /** Content-type: a well-known type, a text type, or a length, the type and parameters. */
        fun contentType(): Pair<String, Params> {
            val params = Params()
            val b = peek()
            if (b >= 128) return wellKnownType(byte() and 0x7F) to params
            if (b >= 32) return text() to params
            val length = valueLength()
            val end = pos + length
            val type = if (peek() >= 128) wellKnownType(byte() and 0x7F) else text()
            while (pos < end) {
                val p = peek()
                if (p >= 128) {
                    when (byte() and 0x7F) {
                        0x01 -> params.charset = integer().toInt() // Charset
                        0x05, 0x17 -> params.name = text() // Name
                        else -> if (pos < end) skipValue()
                    }
                } else {
                    // Untyped parameter: a token name and a value.
                    text()
                    if (pos < end) skipValue()
                }
            }
            pos = end
            return type to params
        }

        fun readMultipart(): List<Part> {
            val count = uintvar().toInt()
            val parts = ArrayList<Part>(count)
            repeat(count) {
                val headersLength = uintvar().toInt()
                val dataLength = uintvar().toInt()
                val headersEnd = pos + headersLength
                val (type, params) = contentType()
                var contentId = ""
                var location = ""
                while (pos < headersEnd) {
                    val field = peek()
                    if (field >= 128) {
                        pos++
                        when (field and 0x7F) {
                            0x40 -> contentId = text() // Content-ID
                            0x0E -> location = text() // Content-Location
                            else -> if (pos < headersEnd) skipValue()
                        }
                    } else {
                        text()
                        if (pos < headersEnd) skipValue()
                    }
                }
                pos = headersEnd
                if (pos + dataLength > bytes.size) throw Malformed("Truncated part")
                val data = bytes.copyOfRange(pos, pos + dataLength)
                pos += dataLength
                parts.add(Part(type, params.name, contentId.trim('<', '>'), location, params.charset, data))
            }
            return parts
        }
    }

    /** The WSP well-known content types an MMS uses. */
    fun wellKnownType(code: Int): String = when (code) {
        0x00 -> "*/*"
        0x01 -> "text/*"
        0x02 -> "text/html"
        0x03 -> "text/plain"
        0x06 -> "text/x-vCalendar"
        0x07 -> "text/x-vCard"
        0x1D -> "image/gif"
        0x1E -> "image/jpeg"
        0x1F -> "image/tiff"
        0x20 -> "image/png"
        0x21 -> "image/vnd.wap.wbmp"
        0x22 -> "application/vnd.wap.multipart.*"
        0x23 -> "application/vnd.wap.multipart.mixed"
        0x26 -> "application/vnd.wap.multipart.alternative"
        0x33 -> "application/vnd.wap.multipart.related"
        else -> "application/octet-stream"
    }

    /** IANA MIBenum -> charset; UTF-8 when unknown. */
    fun charsetFor(mib: Int): Charset = when (mib) {
        3 -> Charsets.US_ASCII
        4 -> Charsets.ISO_8859_1
        1000, 1015 -> Charsets.UTF_16
        1013 -> Charsets.UTF_16BE
        1014 -> Charsets.UTF_16LE
        else -> Charsets.UTF_8
    }

    const val TYPE_SEND_REQ = 0x80
    const val CHARSET_UTF8 = 106

    /**
     * An outgoing message (M-Send.req): to [to], with [parts] (a SMIL layout is added), as
     * multipart/related. The sender is left for the carrier to fill in.
     */
    fun composeSendReq(transactionId: String, to: List<String>, parts: List<Part>): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(0x8C); out.write(TYPE_SEND_REQ) // Message type
        out.write(0x98); Build.text(out, transactionId) // Transaction id
        out.write(0x8D); out.write(0x92) // MMS version 1.2
        out.write(0x89); out.write(1); out.write(0x81) // From: insert-address-token
        for (address in to) {
            out.write(0x97); Build.text(out, encodeAddress(address)) // To
        }
        out.write(0x8A); out.write(0x80) // Message class: personal
        out.write(0x86); out.write(0x81) // Delivery report: no
        out.write(0x90); out.write(0x81) // Read report: no

        val smil = Part("application/smil", "smil.xml", "smil", "smil.xml", CHARSET_UTF8, smilFor(parts).toByteArray())
        val all = listOf(smil) + parts

        // Content type, last: multipart/related, starting at the SMIL part.
        val type = ByteArrayOutputStream()
        type.write(0xB3) // application/vnd.wap.multipart.related
        type.write(0x8A); Build.text(type, "<smil>") // start
        type.write(0x89); Build.text(type, "application/smil") // type
        out.write(0x84); Build.valueLength(out, type.size()); out.write(type.toByteArray())

        Build.uintvar(out, all.size)
        for (part in all) {
            val headers = ByteArrayOutputStream()
            val partType = ByteArrayOutputStream()
            Build.text(partType, part.contentType)
            if (part.contentType.startsWith("text/") || part.contentType == "application/smil") {
                partType.write(0x81); partType.write(0x80 or CHARSET_UTF8) // charset: utf-8
            }
            if (part.name.isNotEmpty()) {
                partType.write(0x85); Build.text(partType, part.name) // name
            }
            Build.valueLength(headers, partType.size()); headers.write(partType.toByteArray())
            headers.write(0xC0); headers.write(0x22); Build.text(headers, "<${part.contentId}>") // Content-ID
            headers.write(0x8E); Build.text(headers, part.contentLocation) // Content-Location
            Build.uintvar(out, headers.size())
            Build.uintvar(out, part.data.size)
            out.write(headers.toByteArray())
            out.write(part.data)
        }
        return out.toByteArray()
    }

    /** "+45 12 34 56 78" -> "+4512345678/TYPE=PLMN"; e-mail addresses as they are. */
    fun encodeAddress(address: String): String {
        if (address.contains('@')) return address
        val clean = address.filter { it.isDigit() || it == '+' }
        return "$clean/TYPE=PLMN"
    }

    /** A layout showing each part in turn, as phones expect. */
    private fun smilFor(parts: List<Part>): String {
        val body = StringBuilder()
        for (part in parts) {
            val src = part.contentLocation.replace("\"", "")
            val element = when {
                part.isImage -> "<img src=\"$src\" region=\"Image\"/>"
                part.isText -> "<text src=\"$src\" region=\"Text\"/>"
                part.contentType.startsWith("audio/") -> "<audio src=\"$src\"/>"
                part.contentType.startsWith("video/") -> "<video src=\"$src\" region=\"Image\"/>"
                else -> "<ref src=\"$src\"/>"
            }
            body.append("<par dur=\"5000ms\">").append(element).append("</par>")
        }
        return "<smil><head><layout><root-layout width=\"100%\" height=\"100%\"/>" +
            "<region id=\"Image\" left=\"0\" top=\"0\" width=\"100%\" height=\"80%\" fit=\"meet\"/>" +
            "<region id=\"Text\" left=\"0\" top=\"80%\" width=\"100%\" height=\"20%\" fit=\"scroll\"/>" +
            "</layout></head><body>$body</body></smil>"
    }

    /** Writing PDUs. */
    object Build {
        fun valueLength(out: ByteArrayOutputStream, length: Int) {
            if (length <= 30) {
                out.write(length)
            } else {
                out.write(31)
                uintvar(out, length)
            }
        }

        fun uintvar(out: ByteArrayOutputStream, value: Int) {
            val bytes = ArrayList<Int>()
            var v = value
            bytes.add(v and 0x7F)
            v = v shr 7
            while (v > 0) {
                bytes.add((v and 0x7F) or 0x80)
                v = v shr 7
            }
            bytes.asReversed().forEach { out.write(it) }
        }

        fun text(out: ByteArrayOutputStream, s: String) {
            out.write(s.toByteArray(Charsets.UTF_8))
            out.write(0)
        }
    }
}
