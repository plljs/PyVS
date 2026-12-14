package jensen.poem.media

import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Bundle
import android.provider.MediaStore
import jensen.poem.cap.sandbox.Attachments
import jensen.poem.core.cap.video.SavedVideo
import jensen.poem.core.cap.video.VideoError
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.io.InputStream

/** 写入 Movies/Poem；失败、取消或超限时删除未发布条目。 */
class VideoExporter(private val context: Context) {
    suspend fun save(input: InputStream, mime: String, name: String): SavedVideo = withContext(Dispatchers.IO) {
        currentCoroutineContext().ensureActive()
        val resolver = context.contentResolver
        val safe = Attachments.safeName(name)
        val display = if (safe.substringAfterLast('.', "").isEmpty()) "$safe.${extensionOf(mime)}" else safe
        val uri = resolver.insert(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, display)
            put(MediaStore.MediaColumns.RELATIVE_PATH, "$DIRECTORY/")
            put(MediaStore.MediaColumns.MIME_TYPE, mime)
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }) ?: throw IllegalStateException("MediaStore insert failed")
        var bytes = 0L
        try {
            resolver.openOutputStream(uri)?.use { output ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val count = input.read(buffer)
                    if (count < 0) break
                    bytes += count
                    if (bytes > AndroidVideoPort.MAX_BYTES) throw VideoError.TooLarge(bytes)
                    output.write(buffer, 0, count)
                }
            } ?: throw IllegalStateException("Cannot open the movie library entry")
            currentCoroutineContext().ensureActive()
            check(resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null) > 0) {
                "Cannot publish the movie library entry"
            }
        } catch (e: Throwable) {
            runCatching { resolver.delete(uri, null, null) }
            throw e
        }
        val actual = runCatching { displayName(resolver, uri) }.getOrNull() ?: display
        SavedVideo("$DIRECTORY/$actual", uri.toString(), bytes)
    }

    /** 启动时只清理本应用在自己的影片目录里遗留的未完成条目。 */
    fun cleanPending() {
        val resolver = context.contentResolver
        val args = Bundle().apply {
            putString(ContentResolver.QUERY_ARG_SQL_SELECTION,
                "${MediaStore.MediaColumns.IS_PENDING} = 1 AND ${MediaStore.MediaColumns.RELATIVE_PATH} = ? AND ${MediaStore.MediaColumns.OWNER_PACKAGE_NAME} = ?")
            putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, arrayOf("$DIRECTORY/", context.packageName))
            putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE)
        }
        val collection = MediaStore.Video.Media.EXTERNAL_CONTENT_URI
        val ids = resolver.query(collection, arrayOf(MediaStore.MediaColumns._ID), args, null)?.use { cursor ->
            buildList { while (cursor.moveToNext()) add(cursor.getLong(0)) }
        }.orEmpty()
        ids.forEach { id -> runCatching { resolver.delete(ContentUris.withAppendedId(collection, id), null, null) } }
    }

    private fun displayName(resolver: ContentResolver, uri: Uri): String? =
        resolver.query(uri, arrayOf(MediaStore.MediaColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }

    private fun extensionOf(mime: String) = when (mime) {
        "video/webm" -> "webm"
        "video/quicktime" -> "mov"
        "video/x-matroska" -> "mkv"
        "video/3gpp" -> "3gp"
        else -> "mp4"
    }

    private companion object { const val DIRECTORY = "Movies/Poem" }
}
