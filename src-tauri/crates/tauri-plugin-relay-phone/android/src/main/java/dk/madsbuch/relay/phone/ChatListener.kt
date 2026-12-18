package dk.madsbuch.relay.phone

import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.telephony.PhoneNumberUtils
import android.telephony.TelephonyManager
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

/**
 * Reads WhatsApp and Messenger messages from their notifications (with the user's
 * notification access) into [ChatStore]. Nothing else is read: other apps'
 * notifications are ignored, and nothing is dismissed or changed.
 *
 * While a chat's notification is showing, Relay can also answer through its Reply
 * button and open the chat through its tap action.
 */
class ChatListener : NotificationListenerService() {
    companion object {
        /** Package → Relay's channel name. */
        private val APPS = mapOf(
            "com.whatsapp" to "whatsapp",
            "com.whatsapp.w4b" to "whatsapp",
            "com.facebook.orca" to "messenger",
            "com.facebook.mlite" to "messenger",
        )

        /** Notifications without the message's own time: repeats within this are the same. */
        private const val LOOSE_MS = 10 * 60_000L

        private val WHATSAPP_JID = Regex("""^(\d{6,15})@s\.whatsapp\.net$""")
        private val COUNT_SUFFIX = Regex("""\s*\(\d+\s+\S+\)$""")

        private val work = Executors.newSingleThreadExecutor()

        private class Live(val reply: Notification.Action?, val open: PendingIntent?, val notificationKey: String)

        /** The showing notification of each chat ("app:key"): how to reply and open it. */
        private val live = ConcurrentHashMap<String, Live>()

        fun hasAccess(context: Context): Boolean =
            NotificationManagerCompat.getEnabledListenerPackages(context).contains(context.packageName)

        /** Android's page for granting Relay notification access. */
        fun accessSettingsIntent(context: Context): Intent {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                return Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS).putExtra(
                    Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME,
                    ComponentName(context, ChatListener::class.java).flattenToString(),
                )
            }
            return Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)
        }

        /** The installed package of [app] (WhatsApp Business if that's the one there). */
        private fun installedPackage(context: Context, app: String): String {
            val packages = APPS.filterValues { it == app }.keys
            return packages.firstOrNull {
                try {
                    context.packageManager.getPackageInfo(it, 0)
                    true
                } catch (_: Exception) {
                    false
                }
            } ?: packages.first()
        }

        fun installed(context: Context, app: String): Boolean =
            APPS.filterValues { it == app }.keys.any {
                try {
                    context.packageManager.getPackageInfo(it, 0)
                    true
                } catch (_: Exception) {
                    false
                }
            }

        class ReplyFailed(message: String) : Exception(message)

        /** Sends [body] through the chat's notification Reply button. */
        fun reply(context: Context, app: String, key: String, body: String) {
            val action = live["$app:$key"]?.reply
                ?: throw ReplyFailed("${label(app)} has no open notification for this chat to reply through. Open ${label(app)} to answer.")
            val inputs = action.remoteInputs ?: throw ReplyFailed("This notification can't be answered")
            val results = Bundle()
            inputs.forEach { results.putCharSequence(it.resultKey, body) }
            val intent = Intent().addFlags(Intent.FLAG_RECEIVER_FOREGROUND)
            RemoteInput.addResultsToIntent(inputs, intent, results)
            try {
                action.actionIntent.send(context, 0, intent)
            } catch (e: PendingIntent.CanceledException) {
                live.remove("$app:$key")
                throw ReplyFailed("The notification went away. Open ${label(app)} to answer.")
            }
            val store = ChatStore.get(context)
            val pkg = store.packageOf(app, key) ?: ""
            store.record(app, key, pkg, "", "", null, listOf(ChatStore.Incoming("", true, System.currentTimeMillis(), body)))
            store.markRead(app, key)
            RelayEvents.smsChanged()
        }

        fun canReply(app: String, key: String): Boolean = live["$app:$key"]?.reply != null

        /**
         * [phone] as wa.me wants it: country code and number, digits only. A number saved
         * the local way ("60 17 84 10") gets the SIM's country code.
         */
        private fun internationalDigits(context: Context, phone: String): String {
            val telephony = context.getSystemService(TelephonyManager::class.java)
            val country = listOf(telephony?.simCountryIso, telephony?.networkCountryIso, Locale.getDefault().country)
                .firstOrNull { !it.isNullOrBlank() }
                ?.uppercase(Locale.ROOT)
            val e164 = country?.let { PhoneNumberUtils.formatNumberToE164(phone, it) }
            return (e164 ?: phone).filter { it.isDigit() }
        }

        /**
         * Opens the chat in its app: the notification's own tap action, a wa.me link (to
         * [phone], else the number Relay saw for the chat), or the app.
         */
        fun open(context: Context, app: String, key: String, phone: String = "", text: String = "") {
            // With a message to write, the chat opens by its number (wa.me carries text; a
            // notification's own intent doesn't).
            if (text.isEmpty()) live["$app:$key"]?.open?.let {
                try {
                    it.send()
                    return
                } catch (_: PendingIntent.CanceledException) {
                }
            }
            val store = ChatStore.get(context)
            val pkg = store.packageOf(app, key) ?: installedPackage(context, app)
            val digits = when {
                phone.isBlank() -> store.phoneOf(app, key).filter { it.isDigit() }
                app == "whatsapp" -> internationalDigits(context, phone)
                else -> phone.filter { it.isDigit() }
            }
            if (app == "whatsapp" && digits.isNotEmpty()) {
                val query = if (text.isEmpty()) "" else "?text=${Uri.encode(text)}"
                val view = Intent(Intent.ACTION_VIEW, Uri.parse("https://wa.me/$digits$query"))
                    .setPackage(pkg)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    context.startActivity(view)
                    return
                } catch (_: Exception) {
                }
            }
            // Relay's Messenger log passes the other person's Facebook id for a 1:1 chat.
            if (app == "messenger" && digits.isNotEmpty()) {
                val view = Intent(Intent.ACTION_VIEW, Uri.parse("https://m.me/$digits"))
                    .setPackage(pkg)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    context.startActivity(view)
                    return
                } catch (_: Exception) {
                }
            }
            if (!launchApp(context, pkg)) throw ReplyFailed("${label(app)} isn't installed")
        }

        /**
         * Opens another app's main screen. Asked by intent rather than looked up, so it
         * works even where Android hides the app from Relay; false if it isn't there.
         */
        fun launchApp(context: Context, pkg: String): Boolean {
            val main = Intent(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_LAUNCHER)
                .setPackage(pkg)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            return try {
                context.startActivity(main)
                true
            } catch (_: Exception) {
                false
            }
        }

        fun label(app: String) = if (app == "whatsapp") "WhatsApp" else "Messenger"
    }

    override fun onListenerConnected() {
        // Catch up on what arrived while Relay wasn't listening.
        val showing = try {
            activeNotifications ?: emptyArray()
        } catch (_: Exception) {
            emptyArray()
        }
        work.execute {
            var changed = false
            showing.forEach { if (read(it)) changed = true }
            if (changed) RelayEvents.smsChanged()
        }
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (sbn.packageName !in APPS) return
        work.execute {
            if (read(sbn)) RelayEvents.smsChanged()
        }
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification) {
        removed(sbn, -1)
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification, rankingMap: RankingMap, reason: Int) {
        removed(sbn, reason)
    }

    /** The chat was read in its app, answered, or swiped away: it's no longer unread. */
    private fun removed(sbn: StatusBarNotification, reason: Int) {
        val app = APPS[sbn.packageName] ?: return
        if (isSummary(sbn.notification)) return
        // Taken down because Relay lost access, or the app was blocked: not read.
        if (reason == REASON_LISTENER_CANCEL || reason == REASON_LISTENER_CANCEL_ALL ||
            reason == REASON_PACKAGE_BANNED || reason == REASON_PACKAGE_SUSPENDED ||
            reason == REASON_USER_STOPPED || reason == REASON_CHANNEL_BANNED
        ) {
            return
        }
        val key = threadKey(sbn, NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(sbn.notification), sbn.notification.extras)
        live.entries.removeIf { it.value.notificationKey == sbn.key }
        // Tapped, or taken down by the app itself as the chat was read there: opened in
        // the app, where any reply is out of Relay's sight. A swipe is only "read".
        val opened = reason == REASON_CLICK || reason == REASON_APP_CANCEL || reason == REASON_APP_CANCEL_ALL
        work.execute {
            val store = ChatStore.get(this)
            val read = store.markRead(app, key)
            val handled = opened && store.markOpened(app, key)
            if (read || handled) RelayEvents.smsChanged()
        }
    }

    private fun isSummary(n: Notification) = n.flags and Notification.FLAG_GROUP_SUMMARY != 0

    /** Records the chat in one notification; true if there was anything new. */
    private fun read(sbn: StatusBarNotification): Boolean {
        val app = APPS[sbn.packageName] ?: return false
        val n = sbn.notification
        if (isSummary(n)) return false
        if (n.flags and (Notification.FLAG_ONGOING_EVENT or Notification.FLAG_FOREGROUND_SERVICE) != 0) return false
        if (n.category in setOf(Notification.CATEGORY_CALL, Notification.CATEGORY_PROGRESS, Notification.CATEGORY_SERVICE)) return false

        val extras = n.extras ?: Bundle()
        val style = try {
            NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(n)
        } catch (_: Exception) {
            null
        }
        val key = threadKey(sbn, style, extras)
        val title = (style?.conversationTitle ?: extras.getCharSequence(Notification.EXTRA_TITLE))
            ?.toString()?.replace(COUNT_SUFFIX, "")?.trim() ?: ""
        val isGroup = style?.isGroupConversation == true || key.endsWith("@g.us")

        val messages = ArrayList<ChatStore.Incoming>()
        var looseMs = 0L
        var phone = phoneFrom(key) ?: phoneFrom(n.shortcutIdCompat()) ?: phoneFrom(sbn.tag)
        if (style != null && style.messages.isNotEmpty()) {
            val me = style.user
            (style.historicMessages + style.messages).forEach { m ->
                val person = m.person
                val outgoing = person == null ||
                    (me.key != null && person.key == me.key) ||
                    (me.name != null && person.name?.toString() == me.name?.toString())
                val body = m.text?.toString()?.takeIf { it.isNotBlank() }
                    ?: if (m.dataMimeType?.startsWith("image/") == true) "📷 Photo" else return@forEach
                if (!outgoing && !isGroup && phone == null) {
                    phone = phoneFrom(person?.uri) ?: phoneFrom(person?.key)
                }
                val sender = person?.name?.toString() ?: ""
                messages.add(ChatStore.Incoming(sender, outgoing, if (m.timestamp > 0) m.timestamp else sbn.postTime, body))
            }
        } else {
            // No message list: the title is the chat, the text its latest message.
            val text = (extras.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: extras.getCharSequence(Notification.EXTRA_TEXT))
                ?.toString()?.trim() ?: ""
            if (text.isEmpty() || title.isEmpty()) return false
            looseMs = LOOSE_MS
            messages.add(ChatStore.Incoming(title, false, if (n.`when` > 0) n.`when` else sbn.postTime, text))
        }
        if (title.isEmpty() && messages.none { it.sender.isNotEmpty() }) return false
        val chatTitle = title.ifEmpty { messages.firstOrNull { !it.outgoing }?.sender ?: "" }

        live["$app:$key"] = Live(replyAction(n), n.contentIntent, sbn.key)
        val added = ChatStore.get(this).record(app, key, sbn.packageName, chatTitle, phone ?: "", isGroup, messages, looseMs)
        return added > 0
    }

    /** What names the chat across notifications: the app's shortcut or tag, else its title. */
    private fun threadKey(sbn: StatusBarNotification, style: NotificationCompat.MessagingStyle?, extras: Bundle?): String {
        sbn.notification.shortcutIdCompat()?.takeIf { it.isNotBlank() }?.let { return it }
        sbn.tag?.takeIf { it.isNotBlank() }?.let { return it }
        val title = (style?.conversationTitle ?: extras?.getCharSequence(Notification.EXTRA_TITLE))
            ?.toString()?.replace(COUNT_SUFFIX, "")?.trim()
        return "title:" + (title ?: sbn.id.toString())
    }

    private fun Notification.shortcutIdCompat(): String? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) shortcutId else null

    /** A number from a WhatsApp chat id ("4512345678@s.whatsapp.net") or a tel: link. */
    private fun phoneFrom(value: String?): String? {
        if (value.isNullOrBlank()) return null
        WHATSAPP_JID.find(value.trim())?.let { return "+" + it.groupValues[1] }
        if (value.startsWith("tel:")) {
            val number = Uri.decode(value.removePrefix("tel:")).trim()
            if (number.count { it.isDigit() } >= 6) return number
        }
        return null
    }

    private fun replyAction(n: Notification): Notification.Action? {
        val actions = n.actions ?: return null
        val withInput = actions.filter { a -> a.remoteInputs?.any { it.allowFreeFormInput } == true }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            withInput.firstOrNull { it.semanticAction == Notification.Action.SEMANTIC_ACTION_REPLY }?.let { return it }
        }
        return withInput.firstOrNull()
    }
}
