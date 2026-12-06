package dk.madsbuch.relay.phone

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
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
import androidx.core.view.WindowCompat
import java.util.concurrent.Executors

private const val ALIAS_CONTACTS = "contacts"
private const val ALIAS_SMS = "sms"
private const val ALIAS_CALLS = "calls"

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
    var before: Long? = null
    var limit: Int = 150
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
    ],
)
class RelayPhonePlugin(private val activity: Activity) : Plugin(activity) {
    private val background = Executors.newSingleThreadExecutor()

    private fun hasPerm(alias: String): Boolean =
        getPermissionState(alias) == PermissionState.GRANTED

    private fun permissionsObject(): JSObject = JSObject()
        .put("contacts", hasPerm(ALIAS_CONTACTS))
        .put("sms", hasPerm(ALIAS_SMS))
        .put("calls", hasPerm(ALIAS_CALLS))

    @Command
    fun getPermissions(invoke: Invoke) {
        invoke.resolve(permissionsObject())
    }

    @Command
    fun requestPermission(invoke: Invoke) {
        val args = invoke.parseArgs(RequestPermissionArgs::class.java)
        val alias = when (args.kind) {
            "contacts" -> ALIAS_CONTACTS
            "sms" -> ALIAS_SMS
            "calls" -> ALIAS_CALLS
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
        val includeSms = hasPerm(ALIAS_SMS)
        val includeCalls = hasPerm(ALIAS_CALLS)
        if ((!includeSms && !includeCalls) || args.phones.isEmpty()) {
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
        if (!hasPerm(ALIAS_SMS) || args.phones.isEmpty()) {
            invoke.resolve(JSObject().put("messages", JSArray()).put("hasMore", false))
            return
        }
        val resolver = activity.contentResolver
        val limit = args.limit.coerceIn(1, 500)
        background.execute {
            try {
                invoke.resolve(Channels.smsThread(resolver, args.phones, args.before, limit))
            } catch (e: Exception) {
                invoke.reject("Failed to read SMS thread: ${e.message}")
            }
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
}
