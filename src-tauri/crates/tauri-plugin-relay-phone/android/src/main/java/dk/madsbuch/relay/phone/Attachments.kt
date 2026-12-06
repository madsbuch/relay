package dk.madsbuch.relay.phone

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.util.Base64
import android.webkit.MimeTypeMap
import app.tauri.plugin.JSObject
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID

/**
 * Files waiting to be sent in a picture message: picked in the composer or shared to Relay
 * from another app. Each is copied into Relay's cache (another app's permission to read it
 * doesn't last), with its name and type beside it, and is known to the page by its id.
 */
internal object Attachments {
    private const val DIR = "relay-attach"
    private const val STALE_MS = 3L * 24 * 60 * 60 * 1000

    /** Larger files are refused outright: no carrier takes them in a picture message. */
    const val MAX_FILE_BYTES = 25L * 1024 * 1024
    private const val PREVIEW_PX = 360

    class Staged(val id: String, val file: File, val name: String, val mime: String) {
        val isImage get() = mime.startsWith("image/")
    }

    class TooLarge(message: String) : Exception(message)

    private fun dir(context: Context) = File(context.cacheDir, DIR).apply { mkdirs() }

    /** Copies [uri] into the cache. */
    fun stage(context: Context, uri: Uri): Staged {
        cleanUp(context)
        val resolver = context.contentResolver
        var name = ""
        var declaredSize = -1L
        try {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
                if (it.moveToFirst()) {
                    name = it.getString(0) ?: ""
                    if (!it.isNull(1)) declaredSize = it.getLong(1)
                }
            }
        } catch (_: Exception) {
        }
        if (name.isBlank()) name = uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        if (declaredSize > MAX_FILE_BYTES) throw TooLarge("$name is too large to send (${sizeLabel(declaredSize)})")

        val mime = (resolver.getType(uri) ?: "").ifBlank {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
                ?: "application/octet-stream"
        }
        val id = UUID.randomUUID().toString()
        val file = File(dir(context), id)
        resolver.openInputStream(uri)?.use { input ->
            file.outputStream().use { output ->
                val buffer = ByteArray(64 * 1024)
                var total = 0L
                while (true) {
                    val n = input.read(buffer)
                    if (n < 0) break
                    total += n
                    if (total > MAX_FILE_BYTES) {
                        output.close()
                        file.delete()
                        throw TooLarge("$name is too large to send")
                    }
                    output.write(buffer, 0, n)
                }
            }
        } ?: throw IllegalStateException("Couldn't open $name")

        File(dir(context), "$id.json").writeText(JSONObject().put("name", name).put("mime", mime).toString())
        return Staged(id, file, name, mime)
    }

    /** The files another app shared or attached to a "send SMS" request. */
    fun stageFromIntent(context: Context, intent: Intent): List<Staged> {
        val uris = ArrayList<Uri>()
        when (intent.action) {
            Intent.ACTION_SEND_MULTIPLE -> {
                @Suppress("DEPRECATION")
                intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)?.let { uris.addAll(it) }
            }
            else -> {
                @Suppress("DEPRECATION")
                (intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))?.let { uris.add(it) }
            }
        }
        if (uris.isEmpty()) {
            intent.clipData?.let { clip ->
                for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let { uris.add(it) }
            }
        }
        return uris.distinct().mapNotNull {
            try {
                stage(context, it)
            } catch (_: Exception) {
                null
            }
        }
    }

    fun find(context: Context, id: String): Staged? {
        if (!id.matches(Regex("[0-9a-f-]{36}"))) return null
        val file = File(dir(context), id)
        val meta = File(dir(context), "$id.json")
        if (!file.exists() || !meta.exists()) return null
        return try {
            val json = JSONObject(meta.readText())
            Staged(id, file, json.optString("name", "file"), json.optString("mime", "application/octet-stream"))
        } catch (_: Exception) {
            null
        }
    }

    fun remove(context: Context, id: String) {
        find(context, id)?.let {
            it.file.delete()
            File(dir(context), "$id.json").delete()
        }
    }

    /** What the page shows of a staged file: name, type, size and, for pictures, a thumbnail. */
    fun describe(context: Context, staged: Staged): JSObject = JSObject()
        .put("id", staged.id)
        .put("name", staged.name)
        .put("mime", staged.mime)
        .put("size", staged.file.length())
        .put("preview", if (staged.isImage) preview(staged.file) ?: "" else "")

    private fun preview(file: File): String? = try {
        val bitmap = decodeScaled(file, PREVIEW_PX) ?: return null
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.JPEG, 75, out)
        bitmap.recycle()
        "data:image/jpeg;base64," + Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP)
    } catch (_: Exception) {
        null
    }

    /** A picture no larger than [maxPx] on its longest side, upright. */
    fun decodeScaled(file: File, maxPx: Int): Bitmap? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return ImageDecoder.decodeBitmap(ImageDecoder.createSource(file)) { decoder, info, _ ->
                val w = info.size.width
                val h = info.size.height
                val longest = maxOf(w, h)
                if (longest > maxPx) {
                    val scale = maxPx.toDouble() / longest
                    decoder.setTargetSize(maxOf(1, (w * scale).toInt()), maxOf(1, (h * scale).toInt()))
                }
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            }
        }
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, bounds)
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= maxPx) sample *= 2
        val decoded = BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })
            ?: return null
        val longest = maxOf(decoded.width, decoded.height)
        if (longest <= maxPx) return decoded
        val scale = maxPx.toDouble() / longest
        val scaled = Bitmap.createScaledBitmap(
            decoded,
            maxOf(1, (decoded.width * scale).toInt()),
            maxOf(1, (decoded.height * scale).toInt()),
            true,
        )
        if (scaled != decoded) decoded.recycle()
        return scaled
    }

    fun sizeLabel(bytes: Long): String = when {
        bytes >= 1024 * 1024 -> String.format("%.1f MB", bytes / (1024.0 * 1024.0))
        bytes >= 1024 -> "${bytes / 1024} KB"
        else -> "$bytes bytes"
    }

    private fun cleanUp(context: Context) {
        val cutoff = System.currentTimeMillis() - STALE_MS
        dir(context).listFiles()?.forEach { if (it.lastModified() < cutoff) it.delete() }
    }
}
