package dk.madsbuch.relay.phone

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject

/**
 * WhatsApp and Messenger messages, as Relay saw them in those apps' notifications
 * ([ChatListener]). Kept natively: the listener runs whether or not the page is open.
 *
 * A notification shows only what's new since the chat was last read, so a thread holds
 * the messages that came in while Relay had notification access, plus replies sent from
 * Relay or shown in the notification.
 */
internal class ChatStore private constructor(context: Context) :
    SQLiteOpenHelper(context.applicationContext, "relay_chats.db", null, 2) {

    companion object {
        @Volatile
        private var instance: ChatStore? = null

        fun get(context: Context): ChatStore =
            instance ?: synchronized(this) {
                instance ?: ChatStore(context).also { instance = it }
            }

        /** Snippets and thread lists are capped; bodies are not. */
        private const val SNIPPET_CHARS = 200
    }

    class Incoming(
        val sender: String,
        val outgoing: Boolean,
        val at: Long,
        val body: String,
    )

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """CREATE TABLE threads (
                app TEXT NOT NULL,
                thread_key TEXT NOT NULL,
                package TEXT NOT NULL,
                title TEXT NOT NULL,
                phone TEXT NOT NULL DEFAULT '',
                is_group INTEGER NOT NULL DEFAULT 0,
                read_at INTEGER NOT NULL DEFAULT 0,
                opened_at INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (app, thread_key))""",
        )
        db.execSQL(
            """CREATE TABLE messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                app TEXT NOT NULL,
                thread_key TEXT NOT NULL,
                sender TEXT NOT NULL,
                direction TEXT NOT NULL,
                at INTEGER NOT NULL,
                body TEXT NOT NULL)""",
        )
        db.execSQL("CREATE INDEX messages_thread ON messages (app, thread_key, at)")
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        if (oldVersion < 2) {
            db.execSQL("ALTER TABLE threads ADD COLUMN opened_at INTEGER NOT NULL DEFAULT 0")
        }
    }

    /**
     * Records a chat and its messages; returns how many messages were new. A notification
     * repeats earlier messages each time it's updated, so known ones are skipped:
     * the same sender, text and time, or, for [looseMs] > 0 (times that aren't the
     * message's own), the same text from the same side within that window.
     */
    @Synchronized
    fun record(
        app: String,
        key: String,
        packageName: String,
        title: String,
        phone: String,
        isGroup: Boolean?,
        messages: List<Incoming>,
        looseMs: Long = 0,
    ): Int {
        val db = writableDatabase
        var added = 0
        db.beginTransaction()
        try {
            val thread = ContentValues().apply {
                put("package", packageName)
                if (title.isNotBlank()) put("title", title)
                if (phone.isNotBlank()) put("phone", phone)
                if (isGroup != null) put("is_group", if (isGroup) 1 else 0)
            }
            if (db.update("threads", thread, "app = ? AND thread_key = ?", arrayOf(app, key)) == 0) {
                thread.put("app", app)
                thread.put("thread_key", key)
                if (!thread.containsKey("title")) thread.put("title", "")
                if (!thread.containsKey("is_group")) thread.put("is_group", 0)
                db.insert("threads", null, thread)
            }
            for (m in messages) {
                val body = m.body.trim()
                if (body.isEmpty()) continue
                val direction = if (m.outgoing) "outgoing" else "incoming"
                if (known(db, app, key, m.sender, direction, m.at, body, looseMs)) continue
                db.insert(
                    "messages",
                    null,
                    ContentValues().apply {
                        put("app", app)
                        put("thread_key", key)
                        put("sender", if (m.outgoing) "" else m.sender)
                        put("direction", direction)
                        put("at", m.at)
                        put("body", body)
                    },
                )
                added++
            }
            db.setTransactionSuccessful()
        } finally {
            db.endTransaction()
        }
        return added
    }

    private fun known(
        db: SQLiteDatabase,
        app: String,
        key: String,
        sender: String,
        direction: String,
        at: Long,
        body: String,
        looseMs: Long,
    ): Boolean {
        val exact = db.rawQuery(
            "SELECT 1 FROM messages WHERE app = ? AND thread_key = ? AND at = ? AND body = ? AND direction = ? LIMIT 1",
            arrayOf(app, key, at.toString(), body, direction),
        ).use { it.moveToFirst() }
        if (exact) return true
        // Replies sent from Relay come back in the notification, stamped by the app.
        val window = if (direction == "outgoing") maxOf(looseMs, 5 * 60_000L) else looseMs
        if (window <= 0) return false
        return db.rawQuery(
            "SELECT 1 FROM messages WHERE app = ? AND thread_key = ? AND body = ? AND direction = ? " +
                "AND at BETWEEN ? AND ? LIMIT 1",
            arrayOf(app, key, body, direction, (at - window).toString(), (at + window).toString()),
        ).use { it.moveToFirst() }
    }

    /** The chat was read (its notification went away, or it was opened in Relay). */
    @Synchronized
    fun markRead(app: String, key: String, at: Long = System.currentTimeMillis()): Boolean {
        val values = ContentValues().apply { put("read_at", at) }
        return writableDatabase.update(
            "threads",
            values,
            "app = ? AND thread_key = ? AND read_at < ?",
            arrayOf(app, key, at.toString()),
        ) > 0
    }

    /**
     * The chat was opened in its own app (its notification tapped, or taken down by the
     * app as the chat was read there). Relay can't see replies written in WhatsApp or
     * Messenger, so this is what counts as handled for "waiting on you".
     */
    @Synchronized
    fun markOpened(app: String, key: String, at: Long = System.currentTimeMillis()): Boolean {
        val values = ContentValues().apply { put("opened_at", at) }
        return writableDatabase.update(
            "threads",
            values,
            "app = ? AND thread_key = ? AND opened_at < ?",
            arrayOf(app, key, at.toString()),
        ) > 0
    }

    fun packageOf(app: String, key: String): String? =
        readableDatabase.rawQuery(
            "SELECT package FROM threads WHERE app = ? AND thread_key = ?",
            arrayOf(app, key),
        ).use { if (it.moveToFirst()) it.getString(0) else null }

    fun phoneOf(app: String, key: String): String =
        readableDatabase.rawQuery(
            "SELECT phone FROM threads WHERE app = ? AND thread_key = ?",
            arrayOf(app, key),
        ).use { if (it.moveToFirst()) it.getString(0) ?: "" else "" }

    /** The latest message of each chat, newest first. */
    fun conversations(limit: Int): JSArray {
        val out = JSArray()
        readableDatabase.rawQuery(
            """SELECT t.app, t.thread_key, t.title, t.phone, t.is_group, m.direction, m.at, m.body, m.sender,
                      (SELECT COUNT(*) FROM messages u WHERE u.app = t.app AND u.thread_key = t.thread_key
                          AND u.direction = 'incoming' AND u.at > t.read_at) AS unread,
                      t.opened_at
                 FROM threads t
                 JOIN messages m ON m.id = (SELECT x.id FROM messages x
                                             WHERE x.app = t.app AND x.thread_key = t.thread_key
                                             ORDER BY x.at DESC, x.id DESC LIMIT 1)
                ORDER BY m.at DESC
                LIMIT ?""",
            arrayOf(limit.toString()),
        ).use { c ->
            while (c.moveToNext()) {
                val isGroup = c.getInt(4) != 0
                val body = c.getString(7)
                val sender = c.getString(8)
                val snippet = if (isGroup && sender.isNotBlank()) "$sender: $body" else body
                out.put(
                    JSObject()
                        .put("app", c.getString(0))
                        .put("threadKey", c.getString(1))
                        .put("title", c.getString(2))
                        .put("phone", c.getString(3))
                        .put("isGroup", isGroup)
                        .put("direction", c.getString(5))
                        .put("at", c.getLong(6))
                        .put("snippet", snippet.take(SNIPPET_CHARS))
                        .put("unread", c.getLong(9))
                        .put("openedAt", c.getLong(10)),
                )
            }
        }
        return out
    }

    /** A page of one chat, oldest first, shaped like an SMS thread (sender in `address`). */
    fun thread(app: String, key: String, before: Long?, limit: Int): JSObject {
        val args = arrayListOf(app, key)
        var where = "app = ? AND thread_key = ?"
        if (before != null) {
            where += " AND at < ?"
            args.add(before.toString())
        }
        args.add((limit + 1).toString())
        var readAt = 0L
        var isGroup = false
        readableDatabase.rawQuery(
            "SELECT read_at, is_group FROM threads WHERE app = ? AND thread_key = ?",
            arrayOf(app, key),
        ).use {
            if (it.moveToFirst()) {
                readAt = it.getLong(0)
                isGroup = it.getInt(1) != 0
            }
        }
        val rows = ArrayList<JSObject>()
        readableDatabase.rawQuery(
            "SELECT id, sender, direction, at, body FROM messages WHERE $where ORDER BY at DESC, id DESC LIMIT ?",
            args.toTypedArray(),
        ).use { c ->
            while (c.moveToNext()) {
                val direction = c.getString(2)
                val at = c.getLong(3)
                rows.add(
                    JSObject()
                        .put("id", c.getLong(0))
                        // Only groups name who wrote each message.
                        .put("address", if (isGroup) c.getString(1) else "")
                        .put("direction", direction)
                        .put("status", if (direction == "outgoing") "sent" else "received")
                        .put("at", at)
                        .put("body", c.getString(4))
                        .put("read", direction == "outgoing" || at <= readAt)
                        .put("images", JSArray()),
                )
            }
        }
        val hasMore = rows.size > limit
        val page = rows.take(limit).reversed()
        val messages = JSArray()
        page.forEach { messages.put(it) }
        return JSObject().put("messages", messages).put("hasMore", hasMore)
    }

    /**
     * The latest message in each one-to-one chat, for "last in touch": the chat's number
     * (WhatsApp) or, failing that, its name (Messenger).
     */
    fun touches(): JSArray {
        val out = JSArray()
        readableDatabase.rawQuery(
            """SELECT t.app, t.title, t.phone, MAX(m.at)
                 FROM threads t JOIN messages m ON m.app = t.app AND m.thread_key = t.thread_key
                WHERE t.is_group = 0
                GROUP BY t.app, t.thread_key""",
            null,
        ).use { c ->
            while (c.moveToNext()) {
                out.put(
                    JSObject()
                        .put("channel", c.getString(0))
                        .put("name", c.getString(1))
                        .put("phone", c.getString(2))
                        .put("at", c.getLong(3)),
                )
            }
        }
        return out
    }
}
