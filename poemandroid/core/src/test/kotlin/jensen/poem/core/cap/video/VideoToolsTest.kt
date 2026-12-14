package jensen.poem.core.cap.video

import jensen.poem.core.assembly.knownToolNames
import jensen.poem.core.assembly.toolDispatcher
import jensen.poem.core.model.Part
import jensen.poem.core.run.RunId
import jensen.poem.core.run.RunSpec
import jensen.poem.core.screen.vision.LocScreen
import jensen.poem.core.tool.ActionPass
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

class VideoToolsTest {
    private class Port : VideoPort {
        var reads = 0
        var frames = 0
        var saves = 0
        var failure: Exception? = null
        override suspend fun info(path: String): VideoInfo {
            reads++
            failure?.let { throw it }
            return VideoInfo(path, 2000, 640, 480, "video/mp4", 99, true)
        }
        override suspend fun frames(path: String, count: Int): List<VideoFrame> {
            frames++
            return List(count) { VideoFrame(it * 200L, byteArrayOf(it.toByte())) }
        }
        override suspend fun saveToMovies(path: String, name: String?): SavedVideo {
            saves++
            return SavedVideo("Movies/Poem/${name ?: "clip.mp4"}", "content://poem/video", 99)
        }
    }

    private fun call(tool: String, args: String = """{"path":"/workspace/inbox/clip.mp4"}""") = Part.ToolCall("c", tool, args)
    private fun JsonObject.value(key: String) = getValue(key).jsonPrimitive.content

    @Test fun absentPortOffersNoVideoButNamesRemainKnown() = runTest {
        val dispatcher = toolDispatcher(LocScreen())
        assertFalse(dispatcher.definitions().any { it.name.startsWith("video_") })
        assertTrue(knownToolNames().containsAll(listOf("video_info", "video_frames", "video_save")))
        assertEquals("unknown_tool", dispatcher.execute(call("video_info"), ActionPass()).content.value("error"))
    }

    @Test fun visionFramesIncludeAllTimestampsAndImages() = runTest {
        val port = Port()
        val dispatcher = toolDispatcher(LocScreen(), video = port, visionEnabled = true)
        val result = dispatcher.execute(call("video_frames", """{"path":"/workspace/inbox/clip.mp4","count":3}"""), ActionPass())
        assertEquals("true", result.content.value("ok"))
        assertEquals(3, result.content["frames"]!!.jsonArray.size)
        assertEquals(3, result.images.size)
        assertEquals(1, port.frames)
    }

    @Test fun textModelReadsMetadataWithoutDecodingUnusableFrames() = runTest {
        val port = Port()
        val dispatcher = toolDispatcher(LocScreen(), video = port)
        val result = dispatcher.execute(call("video_frames"), ActionPass())
        assertEquals("false", result.content.value("vision"))
        assertEquals("2000", result.content.value("durationMs"))
        assertEquals(0, port.frames)
        assertTrue(result.images.isEmpty())
    }

    @Test fun rejectsPathsAndFrameCountsBeforePortAccess() = runTest {
        val port = Port()
        val dispatcher = toolDispatcher(LocScreen(), video = port)
        listOf("/etc/passwd", "/workspace/../secret.mp4", "/workspace//a.mp4", "/workspace/./a.mp4", "/workspace/a\\b.mp4").forEach { path ->
            val args = JsonObject(mapOf("path" to JsonPrimitive(path))).toString()
            assertEquals(path, "invalid_arguments", dispatcher.execute(call("video_info", args), ActionPass()).content.value("error"))
        }
        assertEquals("invalid_arguments", dispatcher.execute(call("video_frames", """{"path":"/workspace/a.mp4","count":13}"""), ActionPass()).content.value("error"))
        assertEquals(0, port.reads)
    }

    @Test fun saveRequestsPoemConfirmationAndReadOnlyTasksCannotSave() = runTest {
        val port = Port()
        val dispatcher = toolDispatcher(LocScreen(), video = port)
        val args = JsonObject(mapOf("path" to JsonPrimitive("/workspace/inbox/clip.mp4")))
        assertNotNull(dispatcher.approvalRisk("video_save", args)?.ask)
        val saved = dispatcher.execute(call("video_save"), ActionPass()).content
        assertEquals("Movies/Poem/clip.mp4", saved.value("savedAs"))
        assertEquals(1, port.saves)
        val readOnly = toolDispatcher(LocScreen(), video = port, runSpec = RunSpec(RunId("read"), "read", "read", readOnly = true))
        assertFalse(readOnly.definitions().any { it.name == "video_save" })
        val blocked = readOnly.execute(call("video_save"), ActionPass()).content
        assertEquals("false", blocked.value("ok"))
        assertEquals(1, port.saves)
    }

    @Test fun typedErrorsAreStableAndCancellationPropagates() = runTest {
        val port = Port()
        val dispatcher = toolDispatcher(LocScreen(), video = port)
        port.failure = VideoError.BadVideo("missing video track")
        assertEquals("video_bad_media", dispatcher.execute(call("video_info"), ActionPass()).content.value("error"))
        port.failure = VideoError.TooLarge(Long.MAX_VALUE)
        assertEquals("video_too_large", dispatcher.execute(call("video_info"), ActionPass()).content.value("error"))
        port.failure = CancellationException("stop")
        try {
            dispatcher.execute(call("video_info"), ActionPass())
            fail("Cancellation must propagate")
        } catch (_: CancellationException) { }
    }

    @Test fun samplingStaysInsideDurationAndDoesNotOverflow() {
        assertEquals(listOf(0L, 500L, 1000L), VideoSampling.times(1001, 3))
        assertEquals(listOf(0L), VideoSampling.times(1, 12))
        assertEquals(listOf(0L), VideoSampling.times(null, 6))
        assertEquals(listOf(500L), VideoSampling.times(1001, 1))
        val times = VideoSampling.times(Long.MAX_VALUE, 12)
        assertEquals(12, times.size)
        assertEquals(Long.MAX_VALUE - 1, times.last())
        assertTrue(times.zipWithNext().all { (a, b) -> a >= 0 && b > a })
    }
}
