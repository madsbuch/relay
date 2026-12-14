package dk.madsbuch.relay.phone

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.graphics.Bitmap
import android.os.Bundle
import android.view.Gravity
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView

/**
 * Facebook's own login page, for Relay's Messenger log. Facebook handles the password,
 * two-factor codes and security checks; Relay never sees the password. Once logged in,
 * the session's cookies (for www.facebook.com) go back to Relay, which uses them to read
 * Messenger. Back or Cancel gives up.
 */
class FacebookLoginActivity : Activity() {
    private lateinit var web: WebView
    private var done = false

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val cookies = CookieManager.getInstance()
        cookies.setAcceptCookie(true)
        if (intent.getBooleanExtra(EXTRA_FRESH, false)) {
            // Log in again from scratch: forget the old Facebook session first.
            clearFacebookCookies(cookies)
        } else if (finishIfLoggedIn()) {
            return
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            fitsSystemWindows = true
        }
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(24, 8, 8, 8)
        }
        bar.addView(
            TextView(this).apply {
                text = "Log in to Facebook for Relay's Messenger log"
                textSize = 15f
            },
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )
        bar.addView(Button(this).apply {
            text = "Cancel"
            setOnClickListener { cancel() }
        })
        root.addView(bar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))

        web = WebView(this)
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        cookies.setAcceptThirdPartyCookies(web, true)
        web.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                finishIfLoggedIn()
            }

            override fun onPageFinished(view: WebView, url: String) {
                finishIfLoggedIn()
            }

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                // Stay on Facebook; anything else (app links, intent: URLs) isn't for this page.
                val host = request.url.host ?: return true
                return !(host == "facebook.com" || host.endsWith(".facebook.com") ||
                    host == "messenger.com" || host.endsWith(".messenger.com"))
            }
        }
        root.addView(web, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        setContentView(root)
        web.loadUrl(LOGIN_URL)
    }

    /** Logged in (the session cookies exist): hand them to Relay. */
    private fun finishIfLoggedIn(): Boolean {
        if (done) return true
        val all = CookieManager.getInstance().getCookie(COOKIE_URL) ?: return false
        val names = all.split(";").map { it.trim().substringBefore("=") }.toSet()
        if ("c_user" !in names || "xs" !in names) return false
        done = true
        CookieManager.getInstance().flush()
        setResult(RESULT_OK, Intent().putExtra(EXTRA_COOKIES, all))
        finish()
        return true
    }

    private fun cancel() {
        done = true
        setResult(RESULT_CANCELED)
        finish()
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (::web.isInitialized && web.canGoBack()) web.goBack() else cancel()
    }

    override fun onDestroy() {
        if (::web.isInitialized) web.destroy()
        super.onDestroy()
    }

    companion object {
        const val EXTRA_FRESH = "dk.madsbuch.relay.FACEBOOK_FRESH"
        const val EXTRA_COOKIES = "dk.madsbuch.relay.FACEBOOK_COOKIES"
        private const val LOGIN_URL = "https://www.facebook.com/login/?next=https%3A%2F%2Fwww.facebook.com%2Fmessages%2F"
        private const val COOKIE_URL = "https://www.facebook.com"

        /** Forgets the Facebook session in Android's WebView cookie store. */
        fun clearFacebookCookies(cookies: CookieManager = CookieManager.getInstance()) {
            for (url in listOf("https://www.facebook.com", "https://m.facebook.com", "https://facebook.com")) {
                val all = cookies.getCookie(url) ?: continue
                for (name in all.split(";").map { it.trim().substringBefore("=") }.filter { it.isNotEmpty() }) {
                    cookies.setCookie(url, "$name=; Max-Age=0; Domain=.facebook.com; Path=/")
                    cookies.setCookie(url, "$name=; Max-Age=0; Path=/")
                }
            }
            cookies.flush()
        }
    }
}
