package jensen.poem.media

import android.content.Context
import android.media.MediaMetadataRetriever
import android.webkit.MimeTypeMap
import jensen.poem.cap.sandbox.SandboxDirs
import jensen.poem.cap.sandbox.WorkspaceKey
import jensen.poem.core.cap.video.SavedVideo
import jensen.poem.core.cap.video.VideoError
import jensen.poem.core.cap.video.VideoFrame
import jensen.poem.core.cap.video.VideoInfo
import jensen.poem.core.cap.video.VideoPort
import jensen.poem.core.cap.video.VideoSampling
import jensen.poem.core.workspace.GatedFile
import jensen.poem.core.workspace.SandboxPaths
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

class AndroidVideoPort(
    private val context: Context,
    private val workspaceKey: () -> WorkspaceKey,
) : VideoPort {
    private val dirs by lazy { SandboxDirs(context) }

    override suspend fun info(path: String): VideoInfo = withFile(path) { file ->
        probe(file) { retriever ->
            val meta = VideoProbe.meta(retriever)
            VideoInfo(path, meta.durationMs, meta.width, meta.height, meta.mime ?: mimeOf(path), file.size, meta.hasAudio)
        }
    }

    override suspend fun frames(path: String, count: Int): List<VideoFrame> {
        require(count in 1..12)
        val coroutine = currentCoroutineContext()
        return withFile(path) { file ->
            probe(file) { retriever ->
                VideoSampling.times(VideoProbe.meta(retriever).durationMs, count).mapNotNull { atMs ->
                    coroutine.ensureActive()
                    VideoProbe.frameJpeg(retriever, atMs, 1280)?.let { VideoFrame(atMs, it) }
                }
            }
        }
    }

    override suspend fun saveToMovies(path: String, name: String?): SavedVideo = withFile(path) { file ->
        // 先验证视频轨，再从同一个句柄流式导出；不把任意文件按扩展名当视频保存。
        val meta = probe(file, VideoProbe::meta)
        file.channel().position(0)
        VideoExporter(context).save(file.input(), meta.mime ?: mimeOf(path), name ?: path.substringAfterLast('/'))
    }

    private suspend fun <T> withFile(path: String, block: suspend (GatedFile) -> T): T {
        val prefix = SandboxPaths.WORKSPACE + "/"
        if (!path.startsWith(prefix) || '\\' in path || '\u0000' in path) throw VideoError.Unsupported("The path must be under $prefix")
        val relative = path.removePrefix(prefix)
        if (relative.split('/').any { it.isEmpty() || it == "." || it == ".." }) throw VideoError.Unsupported("Invalid workspace path")
        return dirs.tree.shared {
            withContext(Dispatchers.IO) {
                currentCoroutineContext().ensureActive()
                dirs.gate.openRead(dirs.workspace(workspaceKey()), relative).use { file ->
                    if (file.size > MAX_BYTES) throw VideoError.TooLarge(file.size)
                    block(file)
                }
            }
        }
    }

    private fun <T> probe(file: GatedFile, block: (MediaMetadataRetriever) -> T): T = try {
        VideoProbe.open(file, block)
    } catch (e: CancellationException) {
        throw e
    } catch (e: VideoError) {
        throw e
    } catch (e: Exception) {
        throw VideoError.BadVideo(e.message ?: "Cannot decode this video")
    }

    private fun mimeOf(path: String): String = when (val extension = path.substringAfterLast('.', "").lowercase()) {
        "mkv" -> "video/x-matroska"
        "mov" -> "video/quicktime"
        "m4v" -> "video/x-m4v"
        else -> MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)?.takeIf { it.startsWith("video/") } ?: "video/mp4"
    }

    companion object { const val MAX_BYTES = 1024L * 1024 * 1024 }
}
