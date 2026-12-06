package dk.madsbuch.relay.phone

import android.content.Context
import android.database.ContentObserver
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.CallLog
import android.provider.ContactsContract
import android.provider.Telephony

/**
 * Tells the page when the phone's texts, calls or contacts change, whoever changed them
 * (Relay, another app, the system), so check-ins, lists and histories follow at once.
 *
 * Android only lets an app watch a store it may read, so [attach] is called again whenever
 * permissions are checked, and starts any watcher not running yet.
 */
internal object DataWatcher {
    private val watching = HashSet<Uri>()
    private val handler = Handler(Looper.getMainLooper())

    private val watched = listOf(
        Telephony.MmsSms.CONTENT_URI to "relay:sms-changed",
        Telephony.Sms.CONTENT_URI to "relay:sms-changed",
        CallLog.Calls.CONTENT_URI to "relay:calls-changed",
        ContactsContract.Contacts.CONTENT_URI to "relay:contacts-changed",
    )

    @Synchronized
    fun attach(context: Context) {
        val resolver = context.applicationContext.contentResolver
        for ((uri, event) in watched) {
            if (uri in watching) continue
            try {
                resolver.registerContentObserver(
                    uri,
                    true,
                    object : ContentObserver(handler) {
                        override fun onChange(selfChange: Boolean) {
                            RelayEvents.changed(event)
                        }
                    },
                )
                watching.add(uri)
            } catch (_: SecurityException) {
                // Not allowed to read it yet: tried again after the next permission check.
            }
        }
    }
}
