package dk.madsbuch.relay.phone

import android.content.ContentResolver
import android.provider.ContactsContract.CommonDataKinds.Email
import android.provider.ContactsContract.CommonDataKinds.Note
import android.provider.ContactsContract.CommonDataKinds.Organization
import android.provider.ContactsContract.CommonDataKinds.Phone
import android.provider.ContactsContract.CommonDataKinds.StructuredName
import android.provider.ContactsContract.Contacts as AndroidContacts
import android.provider.ContactsContract.Data
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject

internal object Contacts {
    private class Number(val value: String, val superPrimary: Boolean, val mobile: Boolean)

    private class Entry(val lookupKey: String, var name: String) {
        val numbers = ArrayList<Number>()
        val emails = LinkedHashSet<String>()
        var givenName: String? = null
        var familyName: String? = null
        var company: String? = null
        var jobTitle: String? = null
        var note: String? = null

        fun phones(): List<String> = numbers
            .sortedWith(compareByDescending<Number> { it.superPrimary }.thenByDescending { it.mobile })
            .distinctBy { number -> number.value.filter { it.isDigit() }.takeLast(8) }
            .map { it.value }
    }

    private fun String?.clean(): String? = this?.trim()?.takeIf { it.isNotEmpty() }

    /** Lists all contacts from the phone's address book that have a phone number or email. */
    fun list(resolver: ContentResolver): JSArray {
        val entries = LinkedHashMap<String, Entry>()

        resolver.query(
            Phone.CONTENT_URI,
            arrayOf(Phone.LOOKUP_KEY, Phone.DISPLAY_NAME_PRIMARY, Phone.NUMBER, Phone.IS_SUPER_PRIMARY, Phone.TYPE),
            null,
            null,
            "${Phone.DISPLAY_NAME_PRIMARY} COLLATE NOCASE ASC",
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                val key = cursor.getString(0) ?: continue
                val number = cursor.getString(2).clean() ?: continue
                val name = cursor.getString(1).clean() ?: number
                val entry = entries.getOrPut(key) { Entry(key, name) }
                entry.numbers.add(Number(number, cursor.getInt(3) != 0, cursor.getInt(4) == Phone.TYPE_MOBILE))
            }
        }

        resolver.query(
            Email.CONTENT_URI,
            arrayOf(Email.LOOKUP_KEY, Email.DISPLAY_NAME_PRIMARY, Email.ADDRESS),
            null,
            null,
            "${Email.DISPLAY_NAME_PRIMARY} COLLATE NOCASE ASC",
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                val key = cursor.getString(0) ?: continue
                val email = cursor.getString(2).clean() ?: continue
                val name = cursor.getString(1).clean() ?: email
                val entry = entries.getOrPut(key) { Entry(key, name) }
                entry.emails.add(email)
            }
        }

        if (entries.isEmpty()) return JSArray()

        resolver.query(
            Data.CONTENT_URI,
            arrayOf(Data.LOOKUP_KEY, Data.MIMETYPE, Data.DATA1, Data.DATA2, Data.DATA3, Data.DATA4),
            "${Data.MIMETYPE} IN (?, ?, ?)",
            arrayOf(StructuredName.CONTENT_ITEM_TYPE, Organization.CONTENT_ITEM_TYPE, Note.CONTENT_ITEM_TYPE),
            null,
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                val entry = entries[cursor.getString(0) ?: continue] ?: continue
                when (cursor.getString(1)) {
                    StructuredName.CONTENT_ITEM_TYPE -> if (entry.givenName == null) {
                        entry.givenName = cursor.getString(3).clean()
                        if (entry.givenName != null) entry.familyName = cursor.getString(4).clean()
                    }
                    Organization.CONTENT_ITEM_TYPE -> {
                        if (entry.company == null) entry.company = cursor.getString(2).clean()
                        if (entry.jobTitle == null) entry.jobTitle = cursor.getString(5).clean()
                    }
                    Note.CONTENT_ITEM_TYPE -> if (entry.note == null) entry.note = cursor.getString(2).clean()
                }
            }
        }

        val sorted = entries.values.sortedBy { it.name.lowercase() }
        val result = JSArray()
        for (entry in sorted) {
            result.put(
                JSObject()
                    .put("lookupKey", entry.lookupKey)
                    .put("name", entry.name)
                    .put("givenName", entry.givenName)
                    .put("familyName", entry.familyName)
                    .put("phones", JSArray(entry.phones()))
                    .put("emails", JSArray(entry.emails.toList()))
                    .put("company", entry.company)
                    .put("jobTitle", entry.jobTitle)
                    .put("note", entry.note),
            )
        }
        return result
    }

    fun lookupUri(lookupKey: String): android.net.Uri =
        android.net.Uri.withAppendedPath(AndroidContacts.CONTENT_LOOKUP_URI, android.net.Uri.encode(lookupKey))
}
