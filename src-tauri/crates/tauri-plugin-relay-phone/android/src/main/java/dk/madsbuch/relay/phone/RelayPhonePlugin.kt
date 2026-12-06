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
