package dk.madsbuch.relay.phone

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.provider.Telephony
import android.provider.Telephony.Sms
import android.telephony.SmsMessage

/**
 * Writes to the system SMS store. Only the default SMS app may write; for any other app
 * Android ignores these writes, and stores sent and received texts itself.
 */
internal object SmsStore {
    fun isDefaultSmsApp(context: Context): Boolean =
        Telephony.Sms.getDefaultSmsPackage(context) == context.packageName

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
