package dk.madsbuch.relay.phone

import android.content.Intent
import android.net.Uri
import java.net.URLDecoder

/** Reads the number and draft text from sms:, smsto:, mms: and mmsto: intents. */
internal object Recipients {
    fun address(data: Uri?): String? {
        val part = data?.schemeSpecificPart ?: return null
        return part.substringBefore('?')
            .split(',', ';')
            .map { it.trim() }
            .firstOrNull { it.isNotEmpty() }
    }

    fun body(intent: Intent): String {
        intent.getStringExtra("sms_body")?.let { return it }
        intent.getStringExtra(Intent.EXTRA_TEXT)?.let { return it }
        val query = intent.data?.schemeSpecificPart?.substringAfter('?', "") ?: return ""
        return query.split('&')
            .firstOrNull { it.startsWith("body=") }
            ?.let { URLDecoder.decode(it.removePrefix("body="), "UTF-8") }
            ?: ""
    }
}
