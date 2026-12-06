package dk.madsbuch.relay.phone

import android.app.Activity
import android.content.Intent
import android.os.Bundle

/**
 * Handles "send SMS" links and buttons from other apps (sms:, smsto:, mms:, mmsto:) by
 * opening the conversation in Relay with the draft text filled in.
 */
class ComposeActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val launch = packageManager.getLaunchIntentForPackage(packageName)
        if (launch != null) {
            launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            Recipients.address(intent.data)?.let { launch.putExtra(RelayEvents.EXTRA_OPEN_ADDRESS, it) }
            launch.putExtra(RelayEvents.EXTRA_COMPOSE_BODY, Recipients.body(intent))
            startActivity(launch)
        }
        finish()
    }
}
