package jensen.poem.media

import android.graphics.Bitmap
import android.media.MediaDataSource
import android.media.MediaMetadataRetriever
import jensen.poem.core.cap.video.VideoError
import jensen.poem.core.workspace.GatedFile
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import kotlin.math.max

/** 直接从闸门已核实的句柄解码；不会检查路径后再重开文件，也不缓存整段视频。 */
internal object VideoProbe {
    data class Meta(val durationMs: Long?, val width: Int, val height: Int, val hasAudio: Boolean, val mime: String?)

    fun <T> open(file: GatedFile, block: (MediaMetadataRetriever) -> T): T {
        val retriever = MediaMetadataRetriever()
        try {
            retriever.setDataSource(GatedSource(file))
            return block(retriever)
        } finally {
            runCatching { retriever.release() }
        }
    }

    fun meta(retriever: MediaMetadataRetriever): Meta {
        val width = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
        val height = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
        if (width <= 0 || height <= 0) throw VideoError.BadVideo("No video track could be decoded.")
        val rotation = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0
        val rotated = rotation % 180 != 0
        return Meta(
            retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull()?.takeIf { it >= 0 },
            if (rotated) height else width, if (rotated) width else height,
            retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_AUDIO) == "yes",
            retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_MIMETYPE)?.takeIf { it.startsWith("video/") },
        )
    }

    fun frameJpeg(retriever: MediaMetadataRetriever, atMs: Long, maxSide: Int): ByteArray? {
        require(maxSide > 0)
        val meta = meta(retriever)
        val ratio = minOf(1.0, maxSide.toDouble() / max(meta.width, meta.height))
        // 在解码阶段就限制尺寸，避免先持有整张 4K/8K 位图再缩小。
        val bitmap = retriever.getScaledFrameAtTime(
            atMs.coerceIn(0, Long.MAX_VALUE / 1000) * 1000,
            MediaMetadataRetriever.OPTION_CLOSEST_SYNC,
            max(1, (meta.width * ratio).toInt()), max(1, (meta.height * ratio).toInt()),
        ) ?: return null
        var scaled: Bitmap? = null
        return try {
            val side = max(bitmap.width, bitmap.height)
            scaled = if (side <= maxSide) bitmap else {
                val scale = maxSide.toDouble() / side
                Bitmap.createScaledBitmap(bitmap, max(1, (bitmap.width * scale).toInt()), max(1, (bitmap.height * scale).toInt()), true)
            }
            ByteArrayOutputStream().use { out ->
                if (!scaled.compress(Bitmap.CompressFormat.JPEG, 80, out)) throw VideoError.BadVideo("Cannot encode the video frame.")
                out.toByteArray()
            }
        } finally {
            if (scaled !== bitmap) scaled?.recycle()
            bitmap.recycle()
        }
    }

    private class GatedSource(private val file: GatedFile) : MediaDataSource() {
        override fun getSize(): Long = file.size
        override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
            require(position >= 0 && offset >= 0 && size >= 0 && offset <= buffer.size - size)
            if (size == 0) return 0
            if (position >= file.size) return -1
            val length = minOf(size.toLong(), file.size - position).toInt()
            val read = file.channel().read(ByteBuffer.wrap(buffer, offset, length), position)
            return if (read <= 0) -1 else read
        }
        override fun close() = Unit // 句柄由外层 use 关闭。
    }
}
