package jensen.poem.about

import android.content.ContentValues
import android.content.Context
import android.os.Environment
import android.provider.MediaStore

/** Poem contact image stays unconfigured until its owner supplies one. */
object QrImage {
    val RES: Int? = null
    private const val FILE_NAME = "Poem-author-wechat.jpg"

    /**
     * 存进相册的 Pictures/Poem。经 MediaStore 写自己新建的图片不要存储权限(安卓 10 起如此,Poem 最低支持安卓 11)。
     * 写完前标成待定,别的 App 看不到半张图;失败时删掉那一条。
     */
    fun saveToPictures(context: Context): Boolean {
        val resource = RES ?: return false
        val resolver = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, FILE_NAME)
            put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg")
            put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Poem")
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val uri = runCatching { resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values) }.getOrNull() ?: return false
        return runCatching {
            resolver.openOutputStream(uri)!!.use { out -> context.resources.openRawResource(resource).use { it.copyTo(out) } }
            resolver.update(uri, ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }, null, null)
            true
        }.getOrElse {
            runCatching { resolver.delete(uri, null, null) }
            false
        }
    }
}
