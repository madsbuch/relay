package dk.madsbuch.relay.phone

import android.content.ContentResolver
import android.content.ContentValues
import android.provider.CallLog.Calls
import android.provider.Telephony.Sms
import android.telephony.PhoneNumberUtils
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject

internal object Channels {
    private const val HISTORY_LIMIT = 200
    private const val LATEST_MAX_ROWS = 40_000
    private const val UNREAD_MAX = 200
    private const val LATEST_WINDOW_MS = 2L * 365 * 24 * 60 * 60 * 1000

    private fun digits(number: String): String = number.filter { it.isDigit() }

    fun numberSelection(column: String, phones: List<String>): Pair<String, Array<String>>? {
        val suffixes = phones
            .map { digits(it) }
            .filter { it.length >= 5 }
            .map { "%" + it.takeLast(7) }
            .distinct()
        if (suffixes.isEmpty()) return null
        return suffixes.joinToString(" OR ") { "$column LIKE ?" } to suffixes.toTypedArray()
    }

    fun sameNumber(number: String?, phones: List<String>): Boolean =
        number != null && phones.any { PhoneNumberUtils.compare(it, number) }

    /**
     * A phone number as digits (and a leading +), the way texts should be sent and stored:
     * "60 17 84 10" becomes "60178410". Anything that isn't a phone number (a sender name,
     * an email address) is left as it is.
     */
    fun plainNumber(address: String): String {
        val trimmed = address.trim()
        val looksLikeNumber = trimmed.any { it.isDigit() } &&
            trimmed.all { it.isDigit() || it in "+ ()-./\u00A0" }
        return if (looksLikeNumber) trimmed.filter { it.isDigit() || it == '+' } else trimmed
    }

    /**
     * A person's texts: those whose number ends like one of [phones], and every text in
     * Android's conversations with them ([threadIds], from [MmsStore.threadIdsFor]). The
     * conversations catch texts stored with a formatted number ("60 17 84 10"), which the
     * suffix can't match: Relay used to send to a contact's number as written.
     */
    private fun personTextSelection(phones: List<String>, threadIds: Collection<Long>): Pair<String, Array<String>>? {
        val byNumber = numberSelection(Sms.ADDRESS, phones)
        if (threadIds.isEmpty()) return byNumber
        val byThread = "${Sms.THREAD_ID} IN (${threadIds.joinToString(",") { "?" }})"
        val threadArgs = threadIds.map { it.toString() }
        return if (byNumber == null) {
            byThread to threadArgs.toTypedArray()
        } else {
            "${byNumber.first} OR $byThread" to (byNumber.second.toList() + threadArgs).toTypedArray()
        }
    }

    fun personHistory(
        resolver: ContentResolver,
        phones: List<String>,
        includeSms: Boolean,
        includeCalls: Boolean,
    ): JSArray {
        val events = ArrayList<Pair<Long, JSObject>>()

        if (includeSms) {
            personTextSelection(phones, MmsStore.threadIdsFor(resolver, phones))?.let { (where, args) ->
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
    /**
     * Selects one Android conversation by [threadId], or every message with any of [phones]
     * (a person can have several numbers, which Android keeps as separate conversations).
     */
    private fun threadSelection(
        phones: List<String>,
        threadId: Long?,
        personThreads: Collection<Long>,
    ): Pair<String, Array<String>>? =
        if (threadId != null && threadId > 0) {
            "${Sms.THREAD_ID} = ?" to arrayOf(threadId.toString())
        } else {
            personTextSelection(phones, personThreads)
        }

    fun smsThread(
        resolver: ContentResolver,
        phones: List<String>,
        threadId: Long?,
        before: Long?,
        limit: Int,
    ): JSObject {
        // Texts and picture messages (MMS) live apart; read a page of each and merge.
        val candidates = ArrayList<Pair<Long, JSObject>>()
        val byThread = threadId != null && threadId > 0
        val threadIds = HashSet<Long>()
        if (byThread) threadIds.add(threadId!!)
        val personThreads: Set<Long> = if (byThread) emptySet() else MmsStore.threadIdsFor(resolver, phones)

        threadSelection(phones, threadId, personThreads)?.let { (numberWhere, numberArgs) ->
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
                arrayOf(Sms._ID, Sms.ADDRESS, Sms.DATE, Sms.TYPE, Sms.BODY, Sms.READ, Sms.THREAD_ID),
                where.toString(),
                args.toTypedArray(),
                "${Sms.DATE} DESC",
            )?.use { cursor ->
                while (cursor.moveToNext() && candidates.size <= limit) {
                    val address = cursor.getString(1)
                    if (!byThread && !sameNumber(address, phones)) continue
                    val (direction, status) = when (cursor.getInt(3)) {
                        Sms.MESSAGE_TYPE_INBOX -> "incoming" to "received"
                        Sms.MESSAGE_TYPE_SENT -> "outgoing" to "sent"
                        Sms.MESSAGE_TYPE_OUTBOX, Sms.MESSAGE_TYPE_QUEUED -> "outgoing" to "sending"
                        Sms.MESSAGE_TYPE_FAILED -> "outgoing" to "failed"
                        else -> continue
                    }
                    threadIds.add(cursor.getLong(6))
                    val at = cursor.getLong(2)
                    candidates.add(
                        at to JSObject()
                            .put("id", cursor.getLong(0))
                            .put("address", address ?: "")
                            .put("direction", direction)
                            .put("status", status)
                            .put("at", at)
                            .put("body", cursor.getString(4) ?: "")
                            .put("read", cursor.getInt(5) != 0)
                            .put("images", JSArray()),
                    )
                }
            }
        }

        threadIds.addAll(personThreads)
        val mms = MmsStore.rows(resolver, threadIds, before, limit + 1)
        for (row in mms) candidates.add(row.atMs to JSObject().put("mms", row.id))

        candidates.sortByDescending { it.first }
        val hasMore = candidates.size > limit
        val page = candidates.take(limit)

        val rowsById = mms.associateBy { it.id }
        val result = JSArray()
        for ((_, msg) in page.asReversed()) {
            val row = if (msg.has("mms")) rowsById[msg.getLong("mms")] else null
            result.put(if (row != null) mmsMessage(resolver, row) else msg)
        }
        return JSObject().put("messages", result).put("hasMore", hasMore)
    }

    /** A picture message as a thread message; its id is negative, apart from texts' ids. */
    private fun mmsMessage(resolver: ContentResolver, row: MmsStore.Row): JSObject {
        val content = MmsStore.content(resolver, row.id)
        val images = JSArray()
        content.imageParts.forEach { part -> MmsStore.imageDataUrl(resolver, part)?.let { images.put(it) } }
        val body = if (content.text.isEmpty() && content.imageParts.isEmpty()) "Picture message" else content.text
        return JSObject()
            .put("id", -row.id)
            .put("address", MmsStore.address(resolver, row.id, row.incoming))
            .put("direction", row.direction)
            .put("status", row.status)
            .put("at", row.atMs)
            .put("body", body)
            .put("read", row.read)
            .put("images", images)
    }

    /** Latest message per Android conversation, newest first, with unread counts. */
    fun conversations(resolver: ContentResolver, limit: Int): JSArray {
        // unreadAt: when each unread incoming message arrived (newest first, capped), so
        // Relay can discount the ones it has already shown: Android only lets the default
        // SMS app store read state.
        // replied: the user has written in this conversation (any message not received).
        class Entry(
            var address: String,
            var at: Long,
            var direction: String,
            var status: String,
            var snippet: String,
            val unreadAt: MutableList<Long>,
            var replied: Boolean,
            var mms: MmsStore.Row? = null,
        )

        val byThread = LinkedHashMap<Long, Entry>()
        resolver.query(
            Sms.CONTENT_URI,
            arrayOf(Sms.THREAD_ID, Sms.ADDRESS, Sms.DATE, Sms.TYPE, Sms.BODY, Sms.READ),
            "${Sms.TYPE} != ?",
            arrayOf(Sms.MESSAGE_TYPE_DRAFT.toString()),
            "${Sms.DATE} DESC",
        )?.use { cursor ->
            var rows = 0
            while (cursor.moveToNext() && rows++ < LATEST_MAX_ROWS) {
                val threadId = cursor.getLong(0)
                val type = cursor.getInt(3)
                val unreadIncoming = type == Sms.MESSAGE_TYPE_INBOX && cursor.getInt(5) == 0
                val existing = byThread[threadId]
                if (existing != null) {
                    if (type != Sms.MESSAGE_TYPE_INBOX) existing.replied = true
                    if (unreadIncoming && existing.unreadAt.size < UNREAD_MAX) {
                        existing.unreadAt.add(cursor.getLong(2))
                    }
                    continue
                }
                val direction = if (type == Sms.MESSAGE_TYPE_INBOX) "incoming" else "outgoing"
                val status = when (type) {
                    Sms.MESSAGE_TYPE_INBOX -> "received"
                    Sms.MESSAGE_TYPE_SENT -> "sent"
                    Sms.MESSAGE_TYPE_FAILED -> "failed"
                    else -> "sending"
                }
                byThread[threadId] = Entry(
                    cursor.getString(1) ?: "",
                    cursor.getLong(2),
                    direction,
                    status,
                    cursor.getString(4) ?: "",
                    if (unreadIncoming) mutableListOf(cursor.getLong(2)) else mutableListOf(),
                    type != Sms.MESSAGE_TYPE_INBOX,
                )
            }
        }

        // Picture messages: the latest one may be newer than the latest text, or the
        // conversation may have no texts at all.
        for (row in MmsStore.rows(resolver, null, null, LATEST_MAX_ROWS)) {
            val unreadIncoming = row.incoming && !row.read
            val entry = byThread[row.threadId]
            if (entry == null) {
                byThread[row.threadId] = Entry(
                    "",
                    row.atMs,
                    row.direction,
                    row.status,
                    "",
                    if (unreadIncoming) mutableListOf(row.atMs) else mutableListOf(),
                    !row.incoming,
                    row,
                )
                continue
            }
            if (!row.incoming) entry.replied = true
            if (unreadIncoming && entry.unreadAt.size < UNREAD_MAX) entry.unreadAt.add(row.atMs)
            if (row.atMs > entry.at) {
                entry.at = row.atMs
                entry.direction = row.direction
                entry.status = row.status
                entry.mms = row
            }
        }

        val groups = MmsStore.groupThreadIds(resolver)
        val result = JSArray()
        for ((threadId, entry) in byThread.entries.sortedByDescending { it.value.at }.take(limit)) {
            entry.mms?.let { row ->
                entry.snippet = MmsStore.snippet(MmsStore.content(resolver, row.id))
                if (entry.address.isEmpty()) entry.address = MmsStore.address(resolver, row.id, row.incoming)
            }
            entry.unreadAt.sortDescending()
            val unreadAt = JSArray()
            entry.unreadAt.forEach { unreadAt.put(it) }
            result.put(
                JSObject()
                    .put("threadId", threadId)
                    .put("address", entry.address)
                    .put("at", entry.at)
                    .put("direction", entry.direction)
                    .put("status", entry.status)
                    .put("snippet", entry.snippet)
                    .put("unread", entry.unreadAt.size)
                    .put("unreadAt", unreadAt)
                    .put("replied", entry.replied)
                    .put("isGroup", threadId in groups),
            )
        }
        return result
    }

    /** Marks a conversation read. Only takes effect for the default SMS app. */
    fun markRead(resolver: ContentResolver, phones: List<String>, threadId: Long?): Int {
        val threads = if (threadId != null && threadId > 0) setOf(threadId) else MmsStore.threadIdsFor(resolver, phones)
        val (where, args) = threadSelection(phones, threadId, threads) ?: return 0
        val values = ContentValues().apply {
            put(Sms.READ, 1)
            put(Sms.SEEN, 1)
        }
        val texts = resolver.update(Sms.CONTENT_URI, values, "($where) AND ${Sms.READ} = 0", args)
        return texts + MmsStore.markRead(resolver, threads)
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
