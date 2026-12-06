package dk.madsbuch.relay.phone

import android.content.ContentResolver
import android.provider.CallLog.Calls
import android.provider.Telephony.Sms
import android.telephony.PhoneNumberUtils
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject

internal object Channels {
    private const val HISTORY_LIMIT = 200
    private const val LATEST_MAX_ROWS = 40_000
    private const val LATEST_WINDOW_MS = 2L * 365 * 24 * 60 * 60 * 1000

    private fun digits(number: String): String = number.filter { it.isDigit() }

    private fun numberSelection(column: String, phones: List<String>): Pair<String, Array<String>>? {
        val suffixes = phones
            .map { digits(it) }
            .filter { it.length >= 5 }
            .map { "%" + it.takeLast(7) }
            .distinct()
        if (suffixes.isEmpty()) return null
        return suffixes.joinToString(" OR ") { "$column LIKE ?" } to suffixes.toTypedArray()
    }

    private fun sameNumber(number: String?, phones: List<String>): Boolean =
        number != null && phones.any { PhoneNumberUtils.compare(it, number) }

    fun personHistory(
        resolver: ContentResolver,
        phones: List<String>,
        includeSms: Boolean,
        includeCalls: Boolean,
    ): JSArray {
        val events = ArrayList<Pair<Long, JSObject>>()

        if (includeSms) {
            numberSelection(Sms.ADDRESS, phones)?.let { (where, args) ->
                var count = 0
                resolver.query(
                    Sms.CONTENT_URI,
                    arrayOf(Sms.ADDRESS, Sms.DATE, Sms.TYPE, Sms.BODY),
                    where,
                    args,
                    "${Sms.DATE} DESC",
                )?.use { cursor ->
                    while (cursor.moveToNext() && count < HISTORY_LIMIT) {
                        if (!sameNumber(cursor.getString(0), phones)) continue
                        val direction = when (cursor.getInt(2)) {
                            Sms.MESSAGE_TYPE_INBOX -> "incoming"
                            Sms.MESSAGE_TYPE_SENT, Sms.MESSAGE_TYPE_OUTBOX, Sms.MESSAGE_TYPE_QUEUED -> "outgoing"
                            else -> continue
                        }
                        val at = cursor.getLong(1)
                        val body = cursor.getString(3) ?: ""
                        events.add(
                            at to JSObject()
                                .put("channel", "sms")
                                .put("kind", "text")
                                .put("direction", direction)
                                .put("at", at)
                                .put("body", body)
                                .put("durationSeconds", 0L),
                        )
                        count++
                    }
                }
            }
        }

        if (includeCalls) {
            numberSelection(Calls.NUMBER, phones)?.let { (where, args) ->
                var count = 0
                resolver.query(
                    Calls.CONTENT_URI,
                    arrayOf(Calls.NUMBER, Calls.DATE, Calls.TYPE, Calls.DURATION),
                    where,
                    args,
                    "${Calls.DATE} DESC",
                )?.use { cursor ->
                    while (cursor.moveToNext() && count < HISTORY_LIMIT) {
                        if (!sameNumber(cursor.getString(0), phones)) continue
                        val (direction, label) = when (cursor.getInt(2)) {
                            Calls.INCOMING_TYPE -> "incoming" to "Incoming call"
                            Calls.OUTGOING_TYPE -> "outgoing" to "Outgoing call"
                            Calls.MISSED_TYPE -> "missed" to "Missed call"
                            Calls.REJECTED_TYPE -> "missed" to "Declined call"
                            else -> continue
                        }
                        val at = cursor.getLong(1)
                        val duration = cursor.getLong(3)
                        events.add(
                            at to JSObject()
                                .put("channel", "calls")
                                .put("kind", "call")
                                .put("direction", direction)
                                .put("at", at)
                                .put("body", label)
                                .put("durationSeconds", duration),
                        )
                        count++
                    }
                }
            }
        }

        events.sortByDescending { it.first }
        val result = JSArray()
        for ((_, obj) in events) {
            result.put(obj)
        }
        return result
    }

    /**
     * Reads the full SMS conversation with a person (across all their numbers), oldest first.
     * Pages backwards in time: pass the `at` of the oldest message already shown as [before].
     */
    fun smsThread(
        resolver: ContentResolver,
        phones: List<String>,
        before: Long?,
        limit: Int,
    ): JSObject {
        val messages = ArrayList<JSObject>()
        var hasMore = false

        numberSelection(Sms.ADDRESS, phones)?.let { (numberWhere, numberArgs) ->
            val where = StringBuilder("(").append(numberWhere).append(")")
            val args = numberArgs.toMutableList()
            where.append(" AND ${Sms.TYPE} != ?")
            args.add(Sms.MESSAGE_TYPE_DRAFT.toString())
            if (before != null && before > 0) {
                where.append(" AND ${Sms.DATE} < ?")
                args.add(before.toString())
            }

            resolver.query(
                Sms.CONTENT_URI,
                arrayOf(Sms._ID, Sms.ADDRESS, Sms.DATE, Sms.TYPE, Sms.BODY, Sms.READ),
                where.toString(),
                args.toTypedArray(),
                "${Sms.DATE} DESC",
            )?.use { cursor ->
                while (cursor.moveToNext()) {
                    val address = cursor.getString(1)
                    if (!sameNumber(address, phones)) continue
                    if (messages.size >= limit) {
                        hasMore = true
                        break
                    }
                    val (direction, status) = when (cursor.getInt(3)) {
                        Sms.MESSAGE_TYPE_INBOX -> "incoming" to "received"
                        Sms.MESSAGE_TYPE_SENT -> "outgoing" to "sent"
                        Sms.MESSAGE_TYPE_OUTBOX, Sms.MESSAGE_TYPE_QUEUED -> "outgoing" to "sending"
                        Sms.MESSAGE_TYPE_FAILED -> "outgoing" to "failed"
                        else -> continue
                    }
                    messages.add(
                        JSObject()
                            .put("id", cursor.getLong(0))
                            .put("address", address ?: "")
                            .put("direction", direction)
                            .put("status", status)
                            .put("at", cursor.getLong(2))
                            .put("body", cursor.getString(4) ?: "")
                            .put("read", cursor.getInt(5) != 0),
                    )
                }
            }
        }

        val result = JSArray()
        for (msg in messages.asReversed()) {
            result.put(msg)
        }
        return JSObject().put("messages", result).put("hasMore", hasMore)
    }

    fun latestTouches(
        resolver: ContentResolver,
        includeSms: Boolean,
        includeCalls: Boolean,
    ): JSArray {
        val since = System.currentTimeMillis() - LATEST_WINDOW_MS
        // Map of last-7-digit suffix -> (at, channel)
        val best = HashMap<String, Pair<Long, String>>()

        fun record(rawPhone: String?, at: Long, channel: String) {
            val d = digits(rawPhone ?: return)
            if (d.length < 5) return
            val key = d.takeLast(7)
            val prev = best[key]
            if (prev == null || at > prev.first) {
                best[key] = at to channel
            }
        }

        if (includeSms) {
            resolver.query(
                Sms.CONTENT_URI,
                arrayOf(Sms.ADDRESS, Sms.DATE),
                "${Sms.DATE} > ? AND ${Sms.TYPE} IN (?, ?)",
                arrayOf(since.toString(), Sms.MESSAGE_TYPE_INBOX.toString(), Sms.MESSAGE_TYPE_SENT.toString()),
                "${Sms.DATE} DESC",
            )?.use { cursor ->
                var rows = 0
                while (cursor.moveToNext() && rows++ < LATEST_MAX_ROWS) {
                    record(cursor.getString(0), cursor.getLong(1), "sms")
                }
            }
        }

        if (includeCalls) {
            resolver.query(
                Calls.CONTENT_URI,
                arrayOf(Calls.NUMBER, Calls.DATE),
                "${Calls.DATE} > ?",
                arrayOf(since.toString()),
                "${Calls.DATE} DESC",
            )?.use { cursor ->
                var rows = 0
                while (cursor.moveToNext() && rows++ < LATEST_MAX_ROWS) {
                    record(cursor.getString(0), cursor.getLong(1), "calls")
                }
            }
        }

        val result = JSArray()
        for ((suffix, pair) in best) {
            result.put(
                JSObject()
                    .put("phoneSuffix", suffix)
                    .put("at", pair.first)
                    .put("channel", pair.second),
            )
        }
        return result
    }
}
