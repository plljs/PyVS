package jensen.poem.core.cap.video

data class VideoInfo(
    val path: String,
    val durationMs: Long?,
    val width: Int,
    val height: Int,
    val mime: String,
    val bytes: Long,
    val hasAudio: Boolean,
)

data class VideoFrame(val atMs: Long, val jpeg: ByteArray)
data class SavedVideo(val savedAs: String, val uri: String, val bytes: Long)

/** 所有路径均为当前任务的 /workspace/ 路径，由平台端口经文件闸门打开。 */
interface VideoPort {
    suspend fun info(path: String): VideoInfo
    suspend fun frames(path: String, count: Int): List<VideoFrame>
    suspend fun saveToMovies(path: String, name: String?): SavedVideo
}

sealed class VideoError(message: String) : Exception(message) {
    class Unsupported(message: String) : VideoError(message)
    class BadVideo(message: String) : VideoError(message)
    class TooLarge(val bytes: Long) : VideoError("Video is too large: $bytes bytes")
}

/** 均匀采样；不请求视频结束之后的帧，也不让不可信的时长乘法溢出。 */
object VideoSampling {
    fun times(durationMs: Long?, count: Int): List<Long> {
        require(count in 1..12) { "count must be between 1 and 12" }
        val end = (durationMs?.coerceAtLeast(0) ?: 0).let { if (it > 0) it - 1 else 0 }
        if (count == 1) return listOf(end / 2)
        val divisor = (count - 1).toLong()
        return List(count) { i -> end / divisor * i + end % divisor * i / divisor }.distinct()
    }
}
