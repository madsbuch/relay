package dk.madsbuch.relay.phone

import android.content.Intent
import android.webkit.WebView
import org.json.JSONArray
import app.tauri.plugin.JSObject
import java.lang.ref.WeakReference

/**
 * Bridges native SMS activity (receivers, services, other apps' "send SMS" intents) to
 * the page: window events tell it to refresh, and a pending launch request tells it
 * which conversation to open.
 */
internal object RelayEvents {
    const val EXTRA_OPEN_ADDRESS = "dk.madsbuch.relay.phone.OPEN_ADDRESS"
    const val EXTRA_COMPOSE_BODY = "dk.madsbuch.relay.phone.COMPOSE_BODY"
    /** Staged files ([Attachments]), as a JSON array of their descriptions. */
    const val EXTRA_ATTACHMENTS = "dk.madsbuch.relay.phone.ATTACHMENTS"
    /** Shared to Relay without a recipient: the page asks who to send it to. */
    const val EXTRA_SHARED = "dk.madsbuch.relay.phone.SHARED"

    @Volatile
    private var webView: WeakReference<WebView>? = null

    @Volatile
    private var pendingLaunch: JSObject? = null

    fun attach(view: WebView) {
        webView = WeakReference(view)
    }

    /** Messages were received, sent, failed or marked read. */
    fun smsChanged() = dispatch("relay:sms-changed")

    /**
     * Records a request (from a notification or another app) to open a conversation, or,
     * for things shared to Relay, to pick who to send them to (no address).
     */
    fun handleIntent(intent: Intent?) {
        if (intent == null) return
        val address = intent.getStringExtra(EXTRA_OPEN_ADDRESS)?.trim() ?: ""
        val body = intent.getStringExtra(EXTRA_COMPOSE_BODY) ?: ""
        val attachments = try {
            JSONArray(intent.getStringExtra(EXTRA_ATTACHMENTS) ?: "[]")
        } catch (_: Exception) {
            JSONArray()
        }
        val shared = intent.getBooleanExtra(EXTRA_SHARED, false)
        if (address.isEmpty() && !shared) return
        pendingLaunch = JSObject()
            .put("address", address)
            .put("body", body)
            .put("attachments", attachments)
        // Don't act on it again if the activity is recreated with the same intent.
        intent.removeExtra(EXTRA_OPEN_ADDRESS)
        intent.removeExtra(EXTRA_COMPOSE_BODY)
        intent.removeExtra(EXTRA_ATTACHMENTS)
        intent.removeExtra(EXTRA_SHARED)
        dispatch("relay:launch")
    }

    fun takeLaunch(): JSObject? {
        val launch = pendingLaunch
        pendingLaunch = null
        return launch
    }

    /** Texts, calls or contacts changed (DataWatcher). */
    fun changed(name: String) = dispatch(name)

    private fun dispatch(name: String) {
        val view = webView?.get() ?: return
        view.post { view.evaluateJavascript("window.dispatchEvent(new Event('$name'))", null) }
    }
}
