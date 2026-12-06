package dk.madsbuch.relay.phone

import android.app.role.RoleManager
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.provider.Telephony
import android.provider.Telephony.Sms
import android.telephony.SmsMessage

/**
 * Writes to the system SMS store. Only the default SMS app may write; for any other app
 * Android ignores these writes, and stores sent and received texts itself.
 */
internal object SmsStore {
    /**
     * Relay holds the SMS role (Android 10+), or is the default SMS package. Some phones'
     * telephony reports a different package than the role holder, so the role decides.
     */
    fun isDefaultSmsApp(context: Context): Boolean =
        holdsSmsRole(context) || Telephony.Sms.getDefaultSmsPackage(context) == context.packageName

    private fun holdsSmsRole(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return false
        return try {
            val roles = context.getSystemService(RoleManager::class.java)
            roles != null && roles.isRoleAvailable(RoleManager.ROLE_SMS) && roles.isRoleHeld(RoleManager.ROLE_SMS)
        } catch (_: Exception) {
            false
        }
    }

    /** The app Android's telephony names as the default SMS app, by name where it can. */
    fun defaultSmsAppName(context: Context): String {
        val pkg = Telephony.Sms.getDefaultSmsPackage(context) ?: return ""
        if (pkg == context.packageName) return "Relay"
        return try {
            val pm = context.packageManager
            pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString()
        } catch (_: Exception) {
            pkg
        }
    }

    fun insertIncoming(context: Context, parts: Array<SmsMessage>, subscriptionId: Int): Uri? {
        val first = parts.firstOrNull() ?: return null
        val values = ContentValues().apply {
            put(Sms.ADDRESS, first.displayOriginatingAddress ?: first.originatingAddress ?: "")
            put(Sms.BODY, parts.joinToString("") { it.displayMessageBody ?: it.messageBody ?: "" })
            put(Sms.DATE, System.currentTimeMillis())
            put(Sms.DATE_SENT, first.timestampMillis)
            put(Sms.READ, 0)
            put(Sms.SEEN, 0)
            put(Sms.TYPE, Sms.MESSAGE_TYPE_INBOX)
            put(Sms.PROTOCOL, first.protocolIdentifier)
            first.serviceCenterAddress?.let { put(Sms.SERVICE_CENTER, it) }
            if (subscriptionId >= 0) put(Sms.SUBSCRIPTION_ID, subscriptionId)
        }
        return context.contentResolver.insert(Sms.Inbox.CONTENT_URI, values)
    }

    fun insertOutgoing(context: Context, address: String, body: String, subscriptionId: Int): Uri? {
        val values = ContentValues().apply {
            if (subscriptionId >= 0) put(Sms.SUBSCRIPTION_ID, subscriptionId)
            put(Sms.ADDRESS, address)
            put(Sms.BODY, body)
            put(Sms.DATE, System.currentTimeMillis())
            put(Sms.READ, 1)
            put(Sms.SEEN, 1)
            put(Sms.TYPE, Sms.MESSAGE_TYPE_OUTBOX)
        }
        return context.contentResolver.insert(Sms.Outbox.CONTENT_URI, values)
    }

    fun markSent(context: Context, uri: Uri) {
        val values = ContentValues().apply { put(Sms.TYPE, Sms.MESSAGE_TYPE_SENT) }
        // Leave a message alone if one of its parts already failed.
        context.contentResolver.update(uri, values, "${Sms.TYPE} != ?", arrayOf(Sms.MESSAGE_TYPE_FAILED.toString()))
    }

    fun markFailed(context: Context, uri: Uri, errorCode: Int) {
        val values = ContentValues().apply {
            put(Sms.TYPE, Sms.MESSAGE_TYPE_FAILED)
            put(Sms.ERROR_CODE, errorCode)
        }
        context.contentResolver.update(uri, values, null, null)
    }
}
