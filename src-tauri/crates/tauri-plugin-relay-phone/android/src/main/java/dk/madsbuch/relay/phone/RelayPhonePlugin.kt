package dk.madsbuch.relay.phone

import android.Manifest
import android.app.Activity
import android.app.role.RoleManager
import android.content.ClipData
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.provider.Telephony
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import java.io.File
import java.util.concurrent.Executors

private const val ALIAS_CONTACTS = "contacts"
private const val ALIAS_SMS = "sms"
private const val ALIAS_CALLS = "calls"
private const val ALIAS_SEND = "send"
private const val ALIAS_NOTIFICATIONS = "notifications"
private const val ALIAS_PHONE_STATE = "phoneState"

@InvokeArg
class FacebookLoginArgs {
    var fresh: Boolean = false
}

@InvokeArg
class SmsSimArgs {
    var id: Int = -1
}

@InvokeArg
class AgendaArgs {
    var itemsJson: String = "[]"
}

@InvokeArg
class ShareImageArgs {
    lateinit var pngBase64: String
    var fileName: String = "relay.png"
    var text: String = ""
}

@InvokeArg
class RequestPermissionArgs {
    lateinit var kind: String
}

@InvokeArg
class PersonHistoryArgs {
    var phones: List<String> = listOf()
}

@InvokeArg
class SmsThreadArgs {
    var phones: List<String> = listOf()
    var threadId: Long? = null
    var before: Long? = null
    var limit: Int = 150
}

@InvokeArg
class ConversationsArgs {
    var limit: Int = 300
}

@InvokeArg
class MarkReadArgs {
    var phones: List<String> = listOf()
    var threadId: Long? = null
}

@InvokeArg
class SendSmsArgs {
    lateinit var to: String
    lateinit var body: String
}

@InvokeArg
class SendMmsArgs {
    lateinit var to: String
    var body: String = ""
    var attachments: List<String> = emptyList()
}

@InvokeArg
class ActiveArgs {
    var active: Boolean = false
    /** What's linking: "signal" or "whatsapp". */
    var app: String = "signal"
}

@InvokeArg
class OpenChatArgs {
    lateinit var app: String
    lateinit var threadKey: String
    /** A 1:1 chat's number, when Relay knows it from elsewhere (the WhatsApp link). */
    var phone: String = ""
    /** A message to write in the chat, ready to send (WhatsApp by number only). */
    var text: String = ""
}

@InvokeArg
class AttachmentArgs {
    lateinit var id: String
}

@InvokeArg
class ChatArgs {
    lateinit var app: String
    lateinit var threadKey: String
}

@InvokeArg
class ChatThreadArgs {
    lateinit var app: String
    lateinit var threadKey: String
    var before: Long? = null
    var limit: Int = 150
}

@InvokeArg
class ChatReplyArgs {
    lateinit var app: String
    lateinit var threadKey: String
    lateinit var body: String
}

@InvokeArg
class OpenSignalArgs {
    var phone: String = ""
}

@InvokeArg
class SystemBarsArgs {
    var dark: Boolean = true
    var color: String = "#030404"
}

@InvokeArg
class OpenContactArgs {
    lateinit var lookupKey: String
}

@InvokeArg
class OpenSmsArgs {
    lateinit var phone: String
    var body: String = ""
}

@InvokeArg
class OpenDialerArgs {
    lateinit var phone: String
}

@InvokeArg
class OpenEmailArgs {
    lateinit var email: String
    var subject: String = ""
    var body: String = ""
}

@TauriPlugin(
    permissions = [
        Permission(strings = [Manifest.permission.READ_CONTACTS], alias = ALIAS_CONTACTS),
        Permission(strings = [Manifest.permission.READ_SMS], alias = ALIAS_SMS),
        Permission(strings = [Manifest.permission.READ_CALL_LOG], alias = ALIAS_CALLS),
        Permission(strings = [Manifest.permission.SEND_SMS, Manifest.permission.RECEIVE_SMS], alias = ALIAS_SEND),
        Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = ALIAS_NOTIFICATIONS),
        Permission(strings = [Manifest.permission.READ_PHONE_STATE], alias = ALIAS_PHONE_STATE),
    ],
)
class RelayPhonePlugin(private val activity: Activity) : Plugin(activity) {
    private val background = Executors.newSingleThreadExecutor()

    /** Picture messages take a while to go out; reading threads mustn't wait on them. */
    private val mmsSending = Executors.newSingleThreadExecutor()

    private fun hasPerm(alias: String): Boolean =
        getPermissionState(alias) == PermissionState.GRANTED

    private fun notificationsAllowed(): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || hasPerm(ALIAS_NOTIFICATIONS)

    private fun permissionsObject(): JSObject = JSObject()
        .put("contacts", hasPerm(ALIAS_CONTACTS))
        .put("sms", hasPerm(ALIAS_SMS))
        .put("calls", hasPerm(ALIAS_CALLS))
        .put("canSend", hasPerm(ALIAS_SEND))
        .put("notifications", notificationsAllowed())
        .put("defaultSms", SmsStore.isDefaultSmsApp(activity))
        .put("defaultSmsApp", SmsStore.defaultSmsAppName(activity))
        .put("chats", ChatListener.hasAccess(activity))
        .put("whatsapp", ChatListener.installed(activity, "whatsapp"))
        .put("messenger", ChatListener.installed(activity, "messenger"))

    override fun load(webView: WebView) {
        RelayEvents.attach(webView)
        RelayEvents.handleIntent(activity.intent)
        WindowInsetsBridge.attach(activity, webView)
        DataWatcher.attach(activity)
    }

    override fun onNewIntent(intent: Intent) {
        RelayEvents.handleIntent(intent)
    }

    @Command
    fun getPermissions(invoke: Invoke) {
        DataWatcher.attach(activity)
        invoke.resolve(permissionsObject())
    }

    @Command
    fun requestPermission(invoke: Invoke) {
        val args = invoke.parseArgs(RequestPermissionArgs::class.java)
        val alias = when (args.kind) {
            "contacts" -> ALIAS_CONTACTS
            "sms" -> ALIAS_SMS
            "calls" -> ALIAS_CALLS
            "send" -> ALIAS_SEND
            "phoneState" -> ALIAS_PHONE_STATE
            "notifications" -> {
                if (notificationsAllowed()) {
                    invoke.resolve(permissionsObject())
                    return
                }
                ALIAS_NOTIFICATIONS
            }
            else -> {
                invoke.reject("Unknown permission kind: ${args.kind}")
                return
            }
        }
        if (hasPerm(alias)) {
            invoke.resolve(permissionsObject())
            return
        }
        requestPermissionForAlias(alias, invoke, "onPermissionResult")
    }

    @PermissionCallback
    private fun onPermissionResult(invoke: Invoke) {
        invoke.resolve(permissionsObject())
    }

    @Command
    fun listContacts(invoke: Invoke) {
        if (!hasPerm(ALIAS_CONTACTS)) {
            invoke.resolve(JSObject().put("contacts", JSArray()))
            return
        }
        val resolver = activity.contentResolver
        background.execute {
            try {
                val contacts = Contacts.list(resolver)
                invoke.resolve(JSObject().put("contacts", contacts))
            } catch (e: Exception) {
                invoke.reject("Failed to read contacts: ${e.message}")
            }
        }
    }

    @Command
    fun latestTouches(invoke: Invoke) {
        val includeSms = hasPerm(ALIAS_SMS)
        val includeCalls = hasPerm(ALIAS_CALLS)
        if (!includeSms && !includeCalls) {
            invoke.resolve(JSObject().put("touches", JSArray()))
            return
        }
        val resolver = activity.contentResolver
        background.execute {
            try {
                val touches = Channels.latestTouches(resolver, includeSms, includeCalls)
                invoke.resolve(JSObject().put("touches", touches))
            } catch (e: Exception) {
                invoke.reject("Failed to read channel touches: ${e.message}")
            }
        }
    }

    @Command
    fun personHistory(invoke: Invoke) {
        val args = invoke.parseArgs(PersonHistoryArgs::class.java)
        // Calls only: texts are read in the conversation, not repeated in the history.
        val includeSms = false
        val includeCalls = hasPerm(ALIAS_CALLS)
        if (!includeCalls || args.phones.isEmpty()) {
            invoke.resolve(JSObject().put("events", JSArray()))
            return
        }
        val resolver = activity.contentResolver
        background.execute {
            try {
                val events = Channels.personHistory(resolver, args.phones, includeSms, includeCalls)
                invoke.resolve(JSObject().put("events", events))
            } catch (e: Exception) {
                invoke.reject("Failed to read person history: ${e.message}")
            }
        }
    }

    @Command
    fun smsThread(invoke: Invoke) {
        val args = invoke.parseArgs(SmsThreadArgs::class.java)
        if (!hasPerm(ALIAS_SMS) || (args.phones.isEmpty() && args.threadId == null)) {
            invoke.resolve(JSObject().put("messages", JSArray()).put("hasMore", false))
            return
        }
        val resolver = activity.contentResolver
        val limit = args.limit.coerceIn(1, 500)
        background.execute {
            try {
                invoke.resolve(Channels.smsThread(resolver, args.phones, args.threadId, args.before, limit))
            } catch (e: Exception) {
                invoke.reject("Failed to read SMS thread: ${e.message}")
            }
        }
    }

    @Command
    fun conversations(invoke: Invoke) {
        val args = invoke.parseArgs(ConversationsArgs::class.java)
        if (!hasPerm(ALIAS_SMS)) {
            invoke.resolve(JSObject().put("conversations", JSArray()))
            return
        }
        val resolver = activity.contentResolver
        val limit = args.limit.coerceIn(1, 2000)
        background.execute {
            try {
                invoke.resolve(JSObject().put("conversations", Channels.conversations(resolver, limit)))
            } catch (e: Exception) {
                invoke.reject("Failed to read conversations: ${e.message}")
            }
        }
    }

    @Command
    fun markRead(invoke: Invoke) {
        val args = invoke.parseArgs(MarkReadArgs::class.java)
        val resolver = activity.contentResolver
        background.execute {
            var updated = 0
            try {
                if (SmsStore.isDefaultSmsApp(activity)) {
                    updated = Channels.markRead(resolver, args.phones, args.threadId)
                }
            } catch (_: Exception) {
                // Not allowed to write: nothing to mark.
            }
            Notifier.cancelFor(activity, args.phones)
            invoke.resolve(JSObject().put("updated", updated))
        }
    }

    @Command
    fun sendSms(invoke: Invoke) {
        val args = invoke.parseArgs(SendSmsArgs::class.java)
        val to = args.to.trim()
        val body = args.body.trim()
        if (to.isEmpty() || body.isEmpty()) {
            invoke.reject("A text needs a recipient and a message")
            return
        }
        if (!hasPerm(ALIAS_SEND)) {
            invoke.reject("Relay isn't allowed to send texts yet")
            return
        }
        // A dual-SIM phone set to "ask every time": Relay picks the SIM, and needs to see them.
        if (SmsSender.needsSimChoice() && !SmsSender.canListSims(activity) && !askedForPhoneState) {
            askedForPhoneState = true
            requestPermissionForAlias(ALIAS_PHONE_STATE, invoke, "onSendPermission")
            return
        }
        sendNow(invoke, to, body)
    }

    private var askedForPhoneState = false

    /** Sends whether or not the SIMs may be listed: without, a reply uses its conversation's SIM. */
    @PermissionCallback
    private fun onSendPermission(invoke: Invoke) {
        val args = invoke.parseArgs(SendSmsArgs::class.java)
        sendNow(invoke, args.to.trim(), args.body.trim())
    }

    private fun sendNow(invoke: Invoke, to: String, body: String) {
        background.execute {
            try {
                val confirmed = SmsSender.send(activity, to, body)
                invoke.resolve(JSObject().put("confirmed", confirmed))
            } catch (e: SmsSender.SendFailed) {
                invoke.reject("Text not sent: ${e.message}")
            } catch (e: Exception) {
                invoke.reject("Could not send text: ${e.message}")
            }
        }
    }

    /** Sends a picture message: staged files and an optional text. */
    @Command
    fun sendMms(invoke: Invoke) {
        val args = invoke.parseArgs(SendMmsArgs::class.java)
        val to = args.to.trim()
        if (to.isEmpty() || args.attachments.isEmpty()) {
            invoke.reject("A picture message needs a recipient and a file")
            return
        }
        if (!hasPerm(ALIAS_SEND)) {
            invoke.reject("Relay isn't allowed to send messages yet")
            return
        }
        mmsSending.execute {
            try {
                val confirmed = MmsSender.send(activity, to, args.body, args.attachments)
                invoke.resolve(JSObject().put("confirmed", confirmed))
            } catch (e: SmsSender.SendFailed) {
                invoke.reject("Not sent: ${e.message}")
            } catch (e: Exception) {
                invoke.reject("Could not send the picture message: ${e.message}")
            }
        }
    }

    /** Opens Android's file picker; the picked files are staged for sending. */
    @Command
    fun pickAttachments(invoke: Invoke) {
        val intent = Intent(Intent.ACTION_GET_CONTENT).apply {
            type = "*/*"
            addCategory(Intent.CATEGORY_OPENABLE)
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        try {
            startActivityForResult(invoke, Intent.createChooser(intent, "Attach"), "onAttachmentsPicked")
        } catch (e: Exception) {
            invoke.reject("Could not open the file picker: ${e.message}")
        }
    }

    @ActivityCallback
    private fun onAttachmentsPicked(invoke: Invoke, result: ActivityResult) {
        val data = result.data
        if (result.resultCode != Activity.RESULT_OK || data == null) {
            invoke.resolve(JSObject().put("attachments", JSArray()))
            return
        }
        val uris = ArrayList<Uri>()
        data.clipData?.let { clip -> for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let { uris.add(it) } }
        if (uris.isEmpty()) data.data?.let { uris.add(it) }
        background.execute {
            val list = JSArray()
            val problems = ArrayList<String>()
            for (uri in uris.distinct()) {
                try {
                    list.put(Attachments.describe(activity, Attachments.stage(activity, uri)))
                } catch (e: Exception) {
                    problems.add(e.message ?: "A file couldn't be read")
                }
            }
            if (list.length() == 0 && problems.isNotEmpty()) {
                invoke.reject(problems.joinToString("; "))
            } else {
                invoke.resolve(JSObject().put("attachments", list).put("problems", problems.joinToString("; ")))
            }
        }
    }

    /**
     * Facebook's login page ([FacebookLoginActivity]); resolves with the session's cookies
     * once logged in. `fresh` logs out of the old session first.
     */
    @Command
    fun facebookLogin(invoke: Invoke) {
        val args = invoke.parseArgs(FacebookLoginArgs::class.java)
        val intent = Intent(activity, FacebookLoginActivity::class.java)
            .putExtra(FacebookLoginActivity.EXTRA_FRESH, args.fresh)
        try {
            startActivityForResult(invoke, intent, "onFacebookLogin")
        } catch (e: Exception) {
            invoke.reject("Could not open Facebook's login page: ${e.message}")
        }
    }

    @ActivityCallback
    private fun onFacebookLogin(invoke: Invoke, result: ActivityResult) {
        val cookies = result.data?.getStringExtra(FacebookLoginActivity.EXTRA_COOKIES)
        if (result.resultCode != Activity.RESULT_OK || cookies.isNullOrEmpty()) {
            invoke.reject("Facebook login was cancelled")
            return
        }
        invoke.resolve(JSObject().put("cookies", cookies))
    }

    /** Forgets the Facebook session in Android's cookie store (after logging out). */
    @Command
    fun facebookForget(invoke: Invoke) {
        FacebookLoginActivity.clearFacebookCookies()
        invoke.resolve()
    }

    /** Keeps Relay awake while Signal links ([SignalLinkService]). */
    @Command
    fun setSignalLinking(invoke: Invoke) {
        val args = invoke.parseArgs(ActiveArgs::class.java)
        SignalLinkService.setActive(activity.applicationContext, args.active, args.app)
        invoke.resolve()
    }

    /** Forgets a staged file removed from the composer. */
    @Command
    fun discardAttachment(invoke: Invoke) {
        val args = invoke.parseArgs(AttachmentArgs::class.java)
        Attachments.remove(activity, args.id)
        invoke.resolve()
    }

    /** Asks Android to make Relay the default SMS app. */
    @Command
    fun requestDefaultSms(invoke: Invoke) {
        if (SmsStore.isDefaultSmsApp(activity)) {
            invoke.resolve(permissionsObject())
            return
        }
        val intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val roles = activity.getSystemService(RoleManager::class.java)
            if (roles == null || !roles.isRoleAvailable(RoleManager.ROLE_SMS)) {
                invoke.reject("This phone doesn't let apps become the default SMS app")
                return
            }
            roles.createRequestRoleIntent(RoleManager.ROLE_SMS)
        } else {
            Intent(Telephony.Sms.Intents.ACTION_CHANGE_DEFAULT)
                .putExtra(Telephony.Sms.Intents.EXTRA_PACKAGE_NAME, activity.packageName)
        }
        startActivityForResult(invoke, intent, "onDefaultSmsResult")
    }

    @ActivityCallback
    private fun onDefaultSmsResult(invoke: Invoke, @Suppress("UNUSED_PARAMETER") result: ActivityResult) {
        invoke.resolve(permissionsObject())
    }

    /** WhatsApp and Messenger chats Relay has seen in notifications, newest first. */
    @Command
    fun chatConversations(invoke: Invoke) {
        val args = invoke.parseArgs(ConversationsArgs::class.java)
        background.execute {
            try {
                invoke.resolve(JSObject().put("conversations", ChatStore.get(activity).conversations(args.limit.coerceIn(1, 2000))))
            } catch (e: Exception) {
                invoke.reject("Failed to read chats: ${e.message}")
            }
        }
    }

    @Command
    fun chatThread(invoke: Invoke) {
        val args = invoke.parseArgs(ChatThreadArgs::class.java)
        background.execute {
            try {
                val page = ChatStore.get(activity).thread(args.app, args.threadKey, args.before, args.limit.coerceIn(1, 500))
                invoke.resolve(page.put("canReply", ChatListener.canReply(args.app, args.threadKey)))
            } catch (e: Exception) {
                invoke.reject("Failed to read chat: ${e.message}")
            }
        }
    }

    @Command
    fun chatMarkRead(invoke: Invoke) {
        val args = invoke.parseArgs(ChatArgs::class.java)
        background.execute {
            ChatStore.get(activity).markRead(args.app, args.threadKey)
            invoke.resolve()
        }
    }

    /** The latest message of each one-to-one chat, for "last in touch". */
    @Command
    fun chatTouches(invoke: Invoke) {
        background.execute {
            try {
                invoke.resolve(JSObject().put("touches", ChatStore.get(activity).touches()))
            } catch (e: Exception) {
                invoke.reject("Failed to read chats: ${e.message}")
            }
        }
    }

    /** Answers through the chat's notification, while it's showing. */
    @Command
    fun chatReply(invoke: Invoke) {
        val args = invoke.parseArgs(ChatReplyArgs::class.java)
        val body = args.body.trim()
        if (body.isEmpty()) {
            invoke.reject("Nothing to send")
            return
        }
        background.execute {
            try {
                ChatListener.reply(activity, args.app, args.threadKey, body)
                invoke.resolve()
            } catch (e: Exception) {
                invoke.reject(e.message ?: "Couldn't send")
            }
        }
    }

    @Command
    fun openChat(invoke: Invoke) {
        val args = invoke.parseArgs(OpenChatArgs::class.java)
        try {
            ChatListener.open(activity, args.app, args.threadKey, args.phone, args.text)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject(e.message ?: "Couldn't open the chat")
        }
    }

    /** Android's notification access page for Relay. */
    @Command
    fun openChatAccess(invoke: Invoke) {
        try {
            activity.startActivity(ChatListener.accessSettingsIntent(activity))
            invoke.resolve()
        } catch (_: Exception) {
            try {
                activity.startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS))
                invoke.resolve()
            } catch (e: Exception) {
                invoke.reject("Could not open settings: ${e.message}")
            }
        }
    }

    /**
     * Opens Signal's own app: the chat with [OpenSignalArgs.phone] through a signal.me
     * link (Signal looks the number up), or Signal's chat list for groups and contacts
     * whose number Relay doesn't know.
     */
    @Command
    fun openSignal(invoke: Invoke) {
        val args = invoke.parseArgs(OpenSignalArgs::class.java)
        val signal = "org.thoughtcrime.securesms"
        val digits = args.phone.filter { it.isDigit() }
        if (digits.length >= 6 && args.phone.trim().startsWith("+")) {
            try {
                activity.startActivity(
                    Intent(Intent.ACTION_VIEW, Uri.parse("https://signal.me/#p/+$digits")).setPackage(signal),
                )
                invoke.resolve()
                return
            } catch (_: Exception) {
                // An old Signal without signal.me links: open the app instead.
            }
        }
        if (ChatListener.launchApp(activity, signal)) {
            invoke.resolve()
        } else {
            invoke.reject("Signal isn't installed on this phone")
        }
    }

    /** Relay's App info page, where Android 13+ hides "Allow restricted settings". */
    @Command
    fun openAppInfo(invoke: Invoke) {
        try {
            activity.startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}")),
            )
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not open settings: ${e.message}")
        }
    }

    /** Android stops showing the role dialog after it is declined twice; settings always work. */
    @Command
    fun openDefaultAppsSettings(invoke: Invoke) {
        try {
            activity.startActivity(Intent(Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS))
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not open settings: ${e.message}")
        }
    }

    @Command
    fun takeLaunchRequest(invoke: Invoke) {
        invoke.resolve(JSObject().put("request", RelayEvents.takeLaunch()))
    }

    /** The phone's SIMs and the one picked for texts (`canList` false without permission). */
    @Command
    fun listSims(invoke: Invoke) {
        val choices = SmsSender.simChoices(activity)
        val sims = JSArray()
        choices?.forEach { (id, label) -> sims.put(JSObject().put("id", id).put("label", label)) }
        invoke.resolve(
            JSObject()
                .put("canList", choices != null)
                .put("sims", sims)
                .put("selected", SmsSender.preferredSim(activity) ?: -1),
        )
    }

    /** Picks the SIM texts are sent from (-1: let Relay choose). Kept across restarts. */
    @Command
    fun setSmsSim(invoke: Invoke) {
        val args = invoke.parseArgs(SmsSimArgs::class.java)
        SmsSender.setPreferredSim(activity, args.id)
        invoke.resolve()
    }

    /** Replaces the open check-ins and reminders behind the to-do notification. */
    @Command
    fun setAgenda(invoke: Invoke) {
        val args = invoke.parseArgs(AgendaArgs::class.java)
        try {
            Agenda.set(activity, args.itemsJson)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not update the to-do notification: ${e.message}")
        }
    }

    /** Matches the status and navigation bars to the app theme: icon contrast and background. */
    @Command
    fun setSystemBars(invoke: Invoke) {
        val args = invoke.parseArgs(SystemBarsArgs::class.java)
        activity.runOnUiThread {
            try {
                val window = activity.window
                val color = Color.parseColor(args.color)
                // Ignored once the app is edge-to-edge (Android 15+), where the page shows through.
                @Suppress("DEPRECATION")
                window.statusBarColor = color
                @Suppress("DEPRECATION")
                window.navigationBarColor = color
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    // Drop the translucent scrim Android puts behind 3-button navigation.
                    window.isNavigationBarContrastEnforced = false
                    window.isStatusBarContrastEnforced = false
                }
                val controller = WindowCompat.getInsetsController(window, window.decorView)
                controller.isAppearanceLightStatusBars = !args.dark
                controller.isAppearanceLightNavigationBars = !args.dark
                invoke.resolve()
            } catch (e: Exception) {
                invoke.reject("Could not style system bars: ${e.message}")
            }
        }
    }

    @Command
    fun openContact(invoke: Invoke) {
        val args = invoke.parseArgs(OpenContactArgs::class.java)
        try {
            val intent = Intent(Intent.ACTION_VIEW, Contacts.lookupUri(args.lookupKey))
            activity.startActivity(intent)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not open contact: ${e.message}")
        }
    }

    @Command
    fun openSms(invoke: Invoke) {
        val args = invoke.parseArgs(OpenSmsArgs::class.java)
        try {
            val intent = Intent(Intent.ACTION_SENDTO, Uri.parse("smsto:${Uri.encode(args.phone)}"))
            if (args.body.isNotEmpty()) {
                intent.putExtra("sms_body", args.body)
            }
            activity.startActivity(intent)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not open SMS composer: ${e.message}")
        }
    }

    @Command
    fun openDialer(invoke: Invoke) {
        val args = invoke.parseArgs(OpenDialerArgs::class.java)
        try {
            val intent = Intent(Intent.ACTION_DIAL, Uri.parse("tel:${Uri.encode(args.phone)}"))
            activity.startActivity(intent)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not open dialer: ${e.message}")
        }
    }

    @Command
    fun openEmail(invoke: Invoke) {
        val args = invoke.parseArgs(OpenEmailArgs::class.java)
        try {
            val intent = Intent(Intent.ACTION_SENDTO, Uri.parse("mailto:${Uri.encode(args.email)}"))
            // Most mail apps read the extras; some only the mailto query, so both carry them.
            if (args.subject.isNotEmpty() || args.body.isNotEmpty()) {
                val query = listOf("subject" to args.subject, "body" to args.body)
                    .filter { it.second.isNotEmpty() }
                    .joinToString("&") { "${it.first}=${Uri.encode(it.second)}" }
                intent.data = Uri.parse("mailto:${Uri.encode(args.email)}?$query")
                if (args.subject.isNotEmpty()) intent.putExtra(Intent.EXTRA_SUBJECT, args.subject)
                if (args.body.isNotEmpty()) intent.putExtra(Intent.EXTRA_TEXT, args.body)
            }
            activity.startActivity(intent)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not open email app: ${e.message}")
        }
    }

    /** Share a PNG through the system share sheet (e.g. the Signal link code, to show on another screen). */
    @Command
    fun shareImage(invoke: Invoke) {
        val args = invoke.parseArgs(ShareImageArgs::class.java)
        try {
            val bytes = android.util.Base64.decode(args.pngBase64, android.util.Base64.DEFAULT)
            val dir = File(activity.cacheDir, "relay-share").apply { mkdirs() }
            val file = File(dir, args.fileName.replace(Regex("[^A-Za-z0-9._-]"), "_"))
            file.writeBytes(bytes)
            val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.relay.share", file)
            val send = Intent(Intent.ACTION_SEND).apply {
                type = "image/png"
                putExtra(Intent.EXTRA_STREAM, uri)
                if (args.text.isNotEmpty()) putExtra(Intent.EXTRA_TEXT, args.text)
                clipData = ClipData.newRawUri("", uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            activity.startActivity(Intent.createChooser(send, null))
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject("Could not share: ${e.message}")
        }
    }
}
