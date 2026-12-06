package dk.madsbuch.relay.phone

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import org.json.JSONArray

/**
 * Handles "send SMS" links and buttons from other apps (sms:, smsto:, mms:, mmsto:) by
 * opening the conversation in Relay with the draft text (and any files) filled in, and
 * things shared to Relay from the share sheet, which open a new message to address.
 */
class ComposeActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val request = intent
        val address = Recipients.address(request.data)
        val shared = address == null &&
            (request.action == Intent.ACTION_SEND || request.action == Intent.ACTION_SEND_MULTIPLE)
        val body = Recipients.body(request)
        // Read the files while this activity may still: another app's permission to them
        // is given to this activity, not to Relay's main screen.
        Thread {
            val attachments = JSONArray()
            try {
                Attachments.stageFromIntent(this, request).forEach {
                    attachments.put(Attachments.describe(this, it))
                }
            } catch (_: Exception) {
            }
            runOnUiThread {
                val launch = packageManager.getLaunchIntentForPackage(packageName)
                if (launch != null) {
                    launch.addFlags(
                        Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP,
                    )
                    address?.let { launch.putExtra(RelayEvents.EXTRA_OPEN_ADDRESS, it) }
                    launch.putExtra(RelayEvents.EXTRA_COMPOSE_BODY, body)
                    launch.putExtra(RelayEvents.EXTRA_ATTACHMENTS, attachments.toString())
                    launch.putExtra(RelayEvents.EXTRA_SHARED, shared)
                    startActivity(launch)
                }
                finish()
            }
        }.start()
    }
}
