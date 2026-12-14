package jensen.poem.media

import android.content.ContentValues
import android.content.ContentResolver
import android.graphics.BitmapFactory
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.media.MediaMuxer
import android.net.Uri
import android.os.Bundle
import android.provider.MediaStore
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import jensen.poem.cap.sandbox.SandboxDirs
import jensen.poem.cap.sandbox.WorkspaceKey
import jensen.poem.core.cap.video.VideoError
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.io.IOException
import java.io.InputStream

/** Generates its own silent AVC clip; never reads personal videos. */
@RunWith(AndroidJUnit4::class)
class VideoDeviceTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val key = WorkspaceKey.Conversation("mika125-video-${System.nanoTime()}")
    private val dirs = SandboxDirs(context)
    private val workspace = dirs.workspace(key)
    private val port = AndroidVideoPort(context) { key }
    private val saved = mutableListOf<Uri>()

    @Before fun prepare() {
        assertTrue(workspace.mkdirs())
    }

    @After fun cleanUp() {
        saved.forEach { context.contentResolver.delete(it, null, null) }
        workspace.deleteRecursively()
    }

    @Test fun metadataAndScaledFramesDecodeThroughTheGatedHandle() = runBlocking {
        makeClip(File(workspace, "fixture.mp4"))
        val info = port.info("/workspace/fixture.mp4")
        assertEquals(160, info.width)
        assertEquals(96, info.height)
        assertTrue(info.durationMs!! in 500L..2000L)
        assertFalse(info.hasAudio)
        val frames = port.frames("/workspace/fixture.mp4", 3)
        assertEquals(3, frames.size)
        frames.forEach { frame ->
            val bitmap = BitmapFactory.decodeByteArray(frame.jpeg, 0, frame.jpeg.size)
            assertNotNull(bitmap)
            assertTrue(maxOf(bitmap.width, bitmap.height) <= 1280)
            bitmap.recycle()
        }
        dirs.gate.openRead(workspace, "fixture.mp4").use { file ->
            val jpeg = VideoProbe.open(file) { VideoProbe.frameJpeg(it, 0, 80) }!!
            val bitmap = BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size)
            assertEquals(80, maxOf(bitmap.width, bitmap.height))
            bitmap.recycle()
        }
    }

    @Test fun invalidVideoAndWorkspaceEscapesAreRefused() = runBlocking {
        File(workspace, "fake.mp4").writeText("not a video")
        try { port.info("/workspace/fake.mp4"); fail("Bad video accepted") } catch (_: VideoError.BadVideo) { }
        for (path in listOf("/etc/passwd", "/workspace/../fixture.mp4", "/workspace//fixture.mp4")) {
            try { port.info(path); fail("Invalid path accepted: $path") } catch (_: VideoError.Unsupported) { }
        }
        try { port.frames("/workspace/fixture.mp4", 13); fail("Frame cap ignored") } catch (_: IllegalArgumentException) { }
    }

    @Test fun moviesExportPublishesCompleteBytes() = runBlocking {
        makeClip(File(workspace, "fixture.mp4"))
        val result = port.saveToMovies("/workspace/fixture.mp4", "mika125-${System.nanoTime()}.mp4")
        val uri = Uri.parse(result.uri).also { saved += it }
        VideoExporter(context).cleanPending()
        val original = File(workspace, "fixture.mp4").readBytes()
        context.contentResolver.openInputStream(uri)!!.use { assertArrayEquals(original, it.readBytes()) }
        context.contentResolver.query(uri, arrayOf(MediaStore.MediaColumns.IS_PENDING,
            MediaStore.MediaColumns.RELATIVE_PATH), null, null, null)!!.use {
            assertTrue(it.moveToFirst())
            assertEquals(0, it.getInt(0))
            assertEquals("Movies/Poem/", it.getString(1))
        }
        assertEquals(original.size.toLong(), result.bytes)
    }

    @Test fun failedAndCancelledExportsLeaveNoPendingEntry() = runBlocking {
        for (cancel in listOf(false, true)) {
            val name = "mika125-failed-${System.nanoTime()}.mp4"
            val input = object : InputStream() {
                override fun read(): Int = throw IOException("synthetic failure")
                override fun read(buffer: ByteArray, off: Int, len: Int): Int {
                    if (cancel) throw CancellationException("synthetic cancellation")
                    throw IOException("synthetic failure")
                }
            }
            try { VideoExporter(context).save(input, "video/mp4", name); fail("Failure swallowed") }
            catch (e: Exception) {
                assertTrue(if (cancel) e is CancellationException else e is IOException)
            }
            val query = Bundle().apply {
                putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE)
                putString(ContentResolver.QUERY_ARG_SQL_SELECTION, "${MediaStore.MediaColumns.DISPLAY_NAME} = ?")
                putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, arrayOf(name))
            }
            context.contentResolver.query(MediaStore.Video.Media.EXTERNAL_CONTENT_URI,
                arrayOf(MediaStore.MediaColumns._ID), query, null)!!.use { assertEquals(0, it.count) }
        }
    }

    @Test fun startupCleanupRemovesOwnPendingMovie() {
        val other = context.contentResolver.insert(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, "mika125-other-${System.nanoTime()}.mp4")
            put(MediaStore.MediaColumns.RELATIVE_PATH, "Movies/PoemDeviceTest/")
            put(MediaStore.MediaColumns.MIME_TYPE, "video/mp4")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        })!!.also { saved += it }
        val uri = context.contentResolver.insert(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, "mika125-pending-${System.nanoTime()}.mp4")
            put(MediaStore.MediaColumns.RELATIVE_PATH, "Movies/Poem/")
            put(MediaStore.MediaColumns.MIME_TYPE, "video/mp4")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        })!!.also { saved += it }
        VideoExporter(context).cleanPending()
        context.contentResolver.query(uri, arrayOf(MediaStore.MediaColumns._ID), null, null, null)?.use {
            assertEquals(0, it.count)
        }
        // Android may reject deleting an already removed MediaStore URI as inaccessible.
        saved.remove(uri)
        context.contentResolver.query(other, arrayOf(MediaStore.MediaColumns._ID), null, null, null)!!.use {
            assertEquals(1, it.count)
        }
    }

    private fun makeClip(file: File) {
        // Keep the fixture independent of OEM hardware encoder minimum dimensions.
        val encoder = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.first {
            it.isEncoder && it.isSoftwareOnly && it.supportedTypes.any { type -> type.equals("video/avc", true) }
        }
        val codec = MediaCodec.createByCodecName(encoder.name)
        val muxer = MediaMuxer(file.path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
        var muxing = false
        try {
            codec.configure(MediaFormat.createVideoFormat("video/avc", 160, 96).apply {
                setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible)
                setInteger(MediaFormat.KEY_BIT_RATE, 100_000)
                setInteger(MediaFormat.KEY_FRAME_RATE, 10)
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            }, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            codec.start()
            val info = MediaCodec.BufferInfo()
            var frame = 0
            var track = -1
            val deadline = android.os.SystemClock.elapsedRealtime() + 20_000
            while (true) {
                check(android.os.SystemClock.elapsedRealtime() < deadline) { "Fixture encoder timed out" }
                if (frame <= 10) {
                    val index = codec.dequeueInputBuffer(10_000)
                    if (index >= 0) {
                        val eos = frame == 10
                        val size = if (eos) 0 else 160 * 96 * 3 / 2
                        codec.getInputBuffer(index)!!.apply {
                            clear()
                            if (!eos) put(ByteArray(size) { if (it < 160 * 96) (40 + frame * 10).toByte() else 128.toByte() })
                        }
                        codec.queueInputBuffer(index, 0, size, frame * 100_000L,
                            if (eos) MediaCodec.BUFFER_FLAG_END_OF_STREAM else 0)
                        frame++
                    }
                }
                val index = codec.dequeueOutputBuffer(info, 10_000)
                if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    track = muxer.addTrack(codec.outputFormat)
                    muxer.start()
                    muxing = true
                } else if (index >= 0) {
                    try {
                        if (info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) {
                            check(muxing)
                            muxer.writeSampleData(track, codec.getOutputBuffer(index)!!, info)
                        }
                    } finally { codec.releaseOutputBuffer(index, false) }
                    if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) break
                }
            }
        } finally {
            runCatching { codec.stop() }
            codec.release()
            if (muxing) muxer.stop()
            muxer.release()
        }
    }
}
