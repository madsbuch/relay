package dk.madsbuch.relay.phone

import android.content.Intent
import android.webkit.WebView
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

    @Volatile
    private var webView: WeakReference<WebView>? = null

    @Volatile
    private var pendingLaunch: JSObject? = null

    fun attach(view: WebView) {
        webView = WeakReference(view)
    }

    /** Messages were received, sent, failed or marked read. */
    fun smsChanged() = dispatch("relay:sms-changed")

    /** Records a request (from a notification or another app) to open a conversation. */
    fun handleIntent(intent: Intent?) {
        val address = intent?.getStringExtra(EXTRA_OPEN_ADDRESS)?.trim()
        if (address.isNullOrEmpty()) return
        pendingLaunch = JSObject()
            .put("address", address)
            .put("body", intent.getStringExtra(EXTRA_COMPOSE_BODY) ?: "")
        // Don't act on it again if the activity is recreated with the same intent.
        intent.removeExtra(EXTRA_OPEN_ADDRESS)
        intent.removeExtra(EXTRA_COMPOSE_BODY)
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
