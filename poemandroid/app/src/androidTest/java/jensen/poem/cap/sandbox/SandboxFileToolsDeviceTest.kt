package jensen.poem.cap.sandbox

import android.system.Os
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import jensen.poem.core.assembly.toolDispatcher
import jensen.poem.core.cap.sandbox.SandboxStatus
import jensen.poem.core.model.Part
import jensen.poem.core.screen.uistate.ScreenPort
import jensen.poem.runAction
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.lang.reflect.Proxy

@RunWith(AndroidJUnit4::class)
class SandboxFileToolsDeviceTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val dirs = SandboxDirs(context)
    private val key = WorkspaceKey.Conversation("mika125-files-${System.nanoTime()}")
    private val ws = dirs.workspace(key).apply { mkdirs() }
    private val sandbox = AndroidSandbox(dirs, { SandboxStatus.Ready(false) }, { emptyList() })
    private val screen = Proxy.newProxyInstance(ScreenPort::class.java.classLoader, arrayOf(ScreenPort::class.java)) { _, method, _ ->
        when (method.name) {
            "getAppAccess" -> jensen.poem.core.device.access.AppAccessPolicy.ALLOW
            "getCanShareAudio", "getCanShareImage" -> false
            else -> throw AssertionError("Unexpected screen call: ${method.name}")
        }
    } as ScreenPort
    private val dispatcher by lazy { toolDispatcher(screen, sandbox = sandbox, workspace = { key.wire }) }

    @After fun cleanUp() { ws.deleteRecursively() }

    private suspend fun call(name: String, vararg args: Pair<String, JsonElement>): JsonObject =
        dispatcher.runAction(Part.ToolCall("device-files", name, JsonObject(args.toMap()).toString())).content

    @Test fun lineReadsExactEditingAndStaleWritesUseAndroidDescriptors() = runBlocking {
        val target = File(ws, "笔记.txt").apply { writeText("第一行\r\n第二行\r\n第二行\r\n") }
        Os.chmod(target.path, 0x1E8)
        val read = call("read_file", "path" to JsonPrimitive("笔记.txt"),
            "startLine" to JsonPrimitive(2), "lineCount" to JsonPrimitive(1))
        assertEquals(read.toString(), "第二行\r\n", read["content"]!!.jsonPrimitive.content)
        assertEquals(3, read["totalLines"]!!.jsonPrimitive.int)
        val hash = read["sha256"]!!
        val mismatch = call("edit_file", "path" to JsonPrimitive("笔记.txt"),
            "old" to JsonPrimitive("第二行"), "new" to JsonPrimitive("changed"))
        assertEquals("match_count_mismatch", mismatch["error"]!!.jsonPrimitive.content)
        val edited = call("edit_file", "path" to JsonPrimitive("笔记.txt"), "old" to JsonPrimitive("第二行"),
            "new" to JsonPrimitive(""), "count" to JsonPrimitive(2), "expectedSha256" to hash)
        assertEquals(edited.toString(), 2, edited["replacements"]!!.jsonPrimitive.int)
        assertEquals("第一行\r\n\r\n\r\n", target.readText())
        assertEquals(0x1E8, Os.stat(target.path).st_mode and 0x1FF)
        val stale = call("write_file", "path" to JsonPrimitive("笔记.txt"),
            "content" to JsonPrimitive("bad"), "expectedSha256" to hash)
        assertEquals("file_changed", stale["error"]!!.jsonPrimitive.content)
        assertEquals("第一行\r\n\r\n\r\n", target.readText())
    }

    @Test fun boundedGlobListingDoesNotFollowDirectoryLinks() = runBlocking {
        File(ws, "docs").mkdirs()
        File(ws, "docs/中文.md").writeText("x")
        File(ws, "docs/ignore.txt").writeText("x")
        Os.symlink(File(ws, "docs").path, File(ws, "linked").path)
        val result = call("list_files", "path" to JsonPrimitive("."),
            "glob" to JsonPrimitive("*.md"), "recursive" to JsonPrimitive(true))
        assertFalse(result.toString(), result.containsKey("error"))
        assertTrue(result.toString(), result.toString().contains("中文.md"))
        assertFalse(result.toString(), result.toString().contains("ignore.txt"))
        assertFalse(result.toString(), result.toString().contains("linked/"))
    }
}
