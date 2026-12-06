package dk.madsbuch.relay.phone

import android.app.Activity
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.WebView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.math.roundToInt

/**
 * Owns the window insets for the WebView, so the page layout never depends on what a given
 * Android version, OEM skin or WebView build does with the keyboard.
 *
 * - The window is always edge to edge and never panned or resized by the system.
 * - While the keyboard is open, the WebView's bottom margin is the keyboard's height, so the
 *   page's viewport really ends at the top of the keyboard: headers stay put, flex layouts and
 *   fixed elements follow, and the focused field is scrolled into view by Chromium.
 * - The status bar, navigation bar and cutout sizes reach the page as CSS variables
 *   (`--inset-top`, `--inset-bottom`, `--keyboard`) through `window.__relayApplyInsets`.
 *   The WebView itself gets no insets, so `env(safe-area-inset-*)` stays 0 and can't add to them.
 */
internal object WindowInsetsBridge {
    private var lastScript: String? = null

    fun attach(activity: Activity, webView: WebView) {
        activity.runOnUiThread {
            val window = activity.window
            WindowCompat.setDecorFitsSystemWindows(window, false)
            // With the decor not fitting system windows, adjustResize means "report the keyboard
            // as an inset, don't pan": the default (adjustPan) slides the whole page up.
            @Suppress("DEPRECATION")
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)

            ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
                apply(view as WebView, insets)
                WindowInsetsCompat.CONSUMED
            }
            ViewCompat.requestApplyInsets(webView)
        }
    }

    private fun apply(view: WebView, insets: WindowInsetsCompat) {
        val bars = insets.getInsets(
            WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
        )
        val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
        val keyboardOpen = insets.isVisible(WindowInsetsCompat.Type.ime()) && ime.bottom > bars.bottom
        // The keyboard covers the navigation bar, so it's measured from the bottom of the window.
        val keyboard = if (keyboardOpen) ime.bottom else 0

        setBottomMargin(view, keyboard)

        val density = view.resources.displayMetrics.density
        fun css(px: Int) = (px / density).roundToInt()
        val script = "{let i={top:${css(bars.top)},bottom:${if (keyboardOpen) 0 else css(bars.bottom)}," +
            "left:${css(bars.left)},right:${css(bars.right)},keyboard:${css(keyboard)}};" +
            "window.__relayInsets=i;" +
            "window.__relayApplyInsets?(window.__relayApplyInsets(i),'ok'):'wait'}"
        lastScript = script
        deliver(view, script, attempts = 0)
    }

    private fun setBottomMargin(view: View, px: Int) {
        val params = view.layoutParams
        if (params is ViewGroup.MarginLayoutParams) {
            if (params.bottomMargin != px) {
                params.bottomMargin = px
                view.layoutParams = params
            }
        } else {
            (view.parent as? View)?.let { it.setPadding(it.paddingLeft, it.paddingTop, it.paddingRight, px) }
        }
    }

    /** Insets arrive before the page has loaded; retry until main.js has registered. */
    private fun deliver(view: WebView, script: String, attempts: Int) {
        view.evaluateJavascript(script) { result ->
            if (result?.contains("wait") == true && attempts < 100 && script == lastScript) {
                view.postDelayed({ deliver(view, script, attempts + 1) }, 150)
            }
        }
    }
}
