package dk.madsbuch.relay.phone

import android.Manifest
import android.app.Activity
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Telephony.Sms
import android.telephony.SmsManager
import android.telephony.SubscriptionManager
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

internal object SmsSender {
    const val ACTION_SENT = "dk.madsbuch.relay.phone.SMS_SENT"
    const val EXTRA_URI = "uri"
    const val EXTRA_LAST_PART = "lastPart"
    const val EXTRA_SEND_ID = "sendId"

    /** How long [send] waits for the radio to report each text. */
    private const val RESULT_TIMEOUT_SECONDS = 45L

    private val requestCodes = AtomicInteger((System.currentTimeMillis() % 100_000).toInt())
    private val sendIds = AtomicInteger(1)
    private val pending = ConcurrentHashMap<Int, Outcome>()

    /** The per-part results of one text, filled in by [SmsStatusReceiver]. */
    private class Outcome(parts: Int) {
        val done = CountDownLatch(parts)
        @Volatile var failure: Int? = null
    }

    class SendFailed(message: String) : Exception(message)

    /**
     * Sends a text and waits until Android reports whether it went out, so a text is never
     * dropped silently: Android can discard it before it is sent (no SIM chosen for texts,
     * airplane mode), and only says so through the sent intents.
     *
     * As the default SMS app Relay records it in the SMS store itself (outbox, then sent or
     * failed, by [SmsStatusReceiver]); otherwise Android records it.
     *
     * Returns false if Android hasn't reported back in time: the text may still go out.
     */
    fun send(context: Context, recipient: String, body: String): Boolean {
        // Sent and stored as plain digits, so Relay finds it again by number.
        val to = Channels.plainNumber(recipient)
        val subscriptionId = smsSubscription(context, to)
        val manager = smsManager(context, subscriptionId)
        val parts = manager.divideMessage(body)
        if (parts.isEmpty()) throw SendFailed("The text is empty")
        val uri = if (SmsStore.isDefaultSmsApp(context)) {
            SmsStore.insertOutgoing(context, to, body, subscriptionId)
        } else {
            null
        }

        val sendId = sendIds.getAndIncrement()
        val outcome = Outcome(parts.size)
        pending[sendId] = outcome

        val sentIntents = ArrayList<PendingIntent>(parts.size)
        for (i in parts.indices) {
            val intent = Intent(context, SmsStatusReceiver::class.java)
                .setAction(ACTION_SENT)
                .putExtra(EXTRA_URI, uri?.toString())
                .putExtra(EXTRA_LAST_PART, i == parts.size - 1)
                .putExtra(EXTRA_SEND_ID, sendId)
            sentIntents.add(
                PendingIntent.getBroadcast(
                    context,
                    requestCodes.incrementAndGet(),
                    intent,
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                ),
            )
        }

        try {
            try {
                if (parts.size > 1) {
                    manager.sendMultipartTextMessage(to, null, parts, sentIntents, null)
                } else {
                    manager.sendTextMessage(to, null, parts[0], sentIntents[0], null)
                }
            } catch (e: Exception) {
                uri?.let { SmsStore.markFailed(context, it, -1) }
                throw SendFailed(e.message ?: e.javaClass.simpleName)
            } finally {
                RelayEvents.smsChanged()
            }

            if (!outcome.done.await(RESULT_TIMEOUT_SECONDS, TimeUnit.SECONDS)) return false
            outcome.failure?.let { throw SendFailed(describe(it)) }
            return true
        } finally {
            pending.remove(sendId)
        }
    }

    /** Called by [SmsStatusReceiver] for each part of a text. */
    fun onPartResult(sendId: Int, resultCode: Int) {
        val outcome = pending[sendId] ?: return
        if (resultCode != Activity.RESULT_OK && outcome.failure == null) outcome.failure = resultCode
        outcome.done.countDown()
    }

    /** A dual-SIM phone with no SIM chosen for texts, where Relay must choose one. */
    fun needsSimChoice(): Boolean =
        SubscriptionManager.getDefaultSmsSubscriptionId() == SubscriptionManager.INVALID_SUBSCRIPTION_ID

    fun canListSims(context: Context): Boolean =
        context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED

    /**
     * The SIM to send from. The one picked in Relay wins. Android leaves this to the default SMS app when no SIM is chosen
     * for texts ("ask every time" on a dual-SIM phone), and drops the text otherwise. So:
     * the SIM chosen for texts; else the SIM of the latest text with this number, so a reply
     * leaves from the SIM the conversation is on; else the first active SIM; else the default.
     */
    fun smsSubscription(context: Context, to: String): Int {
        val active = activeSims(context)
        preferredSim(context)
            ?.takeIf { active == null || it in active }
            ?.let { return it }

        val chosen = SubscriptionManager.getDefaultSmsSubscriptionId()
        if (chosen != SubscriptionManager.INVALID_SUBSCRIPTION_ID) return chosen

        lastSubscription(context, to)
            ?.takeIf { active == null || it in active }
            ?.let { return it }
        active?.firstOrNull()?.let { return it }
        return SubscriptionManager.getDefaultSubscriptionId()
    }

    private const val PREFS = "relay_sms"
    private const val KEY_SIM = "sim"

    /** The SIM picked in Relay for texts, if any. */
    fun preferredSim(context: Context): Int? =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getInt(KEY_SIM, -1).takeIf { it >= 0 }

    fun setPreferredSim(context: Context, subscriptionId: Int?) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().apply {
            if (subscriptionId == null || subscriptionId < 0) remove(KEY_SIM) else putInt(KEY_SIM, subscriptionId)
        }.apply()
    }

    /** The active SIMs for the picker: id and a label ("SIM 1 · Telenor"), in slot order. */
    fun simChoices(context: Context): List<Pair<Int, String>>? {
        if (!canListSims(context)) return null
        return try {
            context.getSystemService(SubscriptionManager::class.java)
                ?.activeSubscriptionInfoList
                ?.sortedBy { it.simSlotIndex }
                ?.map { info ->
                    val name = (info.displayName?.toString() ?: "").ifBlank { info.carrierName?.toString() ?: "" }
                    val slot = "SIM ${info.simSlotIndex + 1}"
                    info.subscriptionId to (if (name.isBlank()) slot else "$slot · $name")
                }
                ?: emptyList()
        } catch (_: SecurityException) {
            null
        }
    }

    /** This phone's own numbers, where Android knows them (often it doesn't). */
    @Suppress("DEPRECATION")
    fun ownNumbers(context: Context): List<String> {
        if (!canListSims(context)) return emptyList()
        return try {
            context.getSystemService(SubscriptionManager::class.java)
                ?.activeSubscriptionInfoList
                ?.mapNotNull { it.number?.takeIf { n -> n.isNotBlank() } }
                ?: emptyList()
        } catch (_: Exception) {
            emptyList()
        }
    }

    /** The SIM to fetch a picture message with: the one it arrived on, if Android said. */
    fun managerFor(context: Context, subscriptionId: Int): SmsManager = smsManager(context, subscriptionId)

    /** Active SIMs in slot order, or null without permission to list them. */
    private fun activeSims(context: Context): List<Int>? {
        if (!canListSims(context)) return null
        return try {
            context.getSystemService(SubscriptionManager::class.java)
                ?.activeSubscriptionInfoList
                ?.sortedBy { it.simSlotIndex }
                ?.map { it.subscriptionId }
        } catch (_: SecurityException) {
            null
        }
    }

    private fun lastSubscription(context: Context, to: String): Int? {
        val (numberWhere, numberArgs) = Channels.numberSelection(Sms.ADDRESS, listOf(to)) ?: return null
        return try {
            context.contentResolver.query(
                Sms.CONTENT_URI,
                arrayOf(Sms.ADDRESS, Sms.SUBSCRIPTION_ID),
                "($numberWhere) AND ${Sms.SUBSCRIPTION_ID} >= 0",
                numberArgs,
                "${Sms.DATE} DESC",
            )?.use { cursor ->
                while (cursor.moveToNext()) {
                    if (Channels.sameNumber(cursor.getString(0), listOf(to))) return@use cursor.getInt(1)
                }
                null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun smsManager(context: Context, subscriptionId: Int): SmsManager {
        val valid = subscriptionId != SubscriptionManager.INVALID_SUBSCRIPTION_ID
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val base = context.getSystemService(SmsManager::class.java)
            if (valid) base.createForSubscriptionId(subscriptionId) else base
        } else {
            @Suppress("DEPRECATION")
            if (valid) SmsManager.getSmsManagerForSubscriptionId(subscriptionId) else SmsManager.getDefault()
        }
    }

    fun describe(resultCode: Int): String = when (resultCode) {
        SmsManager.RESULT_ERROR_RADIO_OFF -> "The phone's mobile radio is off (airplane mode?)"
        SmsManager.RESULT_ERROR_NO_SERVICE -> "No mobile service right now"
        SmsManager.RESULT_ERROR_NULL_PDU -> "Android couldn't encode the text"
        SmsManager.RESULT_ERROR_LIMIT_EXCEEDED -> "Android's limit on texts sent was reached; try again shortly"
        SmsManager.RESULT_ERROR_SHORT_CODE_NOT_ALLOWED,
        SmsManager.RESULT_ERROR_SHORT_CODE_NEVER_ALLOWED,
        -> "Android blocked a text to this short number"
        32 /* RESULT_NO_DEFAULT_SMS_APP */ -> "Android needs a default SMS app to send this"
        24 /* RESULT_RIL_NETWORK_REJECT */ -> "The mobile network rejected the text"
        else -> "The text wasn't sent (Android error $resultCode)"
    }
}
