package jensen.poem.cap.sandbox

import android.system.Os
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import jensen.poem.core.workspace.FdSys
import jensen.poem.core.workspace.SandboxError
import jensen.poem.core.workspace.WorkspaceFileGateContract
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File

/** 按句柄的安卓实现跑同一套关口规则,另加只在真机上测得了的:FIFO 不阻塞、检查之后再换文件也碰不到外面。 */
@RunWith(AndroidJUnit4::class)
class WorkspaceFileGateDeviceTest : WorkspaceFileGateContract() {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    override val sys: FdSys = AndroidFdSys
    override fun tempDir(): File = File(context.filesDir, "gate-test-${System.nanoTime()}").apply { mkdirs() }

    @After fun cleanUp() { tmp.deleteRecursively() }

    @Test fun fifoRefusedWithoutBlocking() {
        Os.mkfifo(File(ws, "pipe").path, 0x180)
        val begin = System.currentTimeMillis()
        for (op in listOf<() -> Unit>({ gate.openRead(ws, "pipe").close() }, { gate.openWrite(ws, "pipe", append = false).close() })) {
            try { op(); fail("FIFO accepted") } catch (e: SandboxError) { assertEquals("not_a_file", e.code) }
        }
        assertTrue("took ${System.currentTimeMillis() - begin} ms", System.currentTimeMillis() - begin < 3_000)
    }

    /** 打开之后把目录换成指向外面的链接:句柄上的读写仍是原来那个文件,外面的文件不受影响。 */
    @Test fun swapAfterOpenDoesNotRedirect() {
        File(ws, "d").mkdirs(); File(ws, "d/a.txt").writeText("inside")
        gate.openRead(ws, "d/a.txt").use { g ->
            assertTrue(File(ws, "d").renameTo(File(ws, "d-old")))
            Os.symlink(secret.path, File(ws, "d").path)
            assertEquals("inside", String(g.read(0, 100)))
        }
        val w = gate.createNew(ws, "e/new.txt")
        File(ws, "e").renameTo(File(ws, "e-old")); Os.symlink(secret.path, File(ws, "e").path)
        w.use { it.write("x".toByteArray()) }
        assertFalse(File(secret, "new.txt").exists())
        assertEquals("x", File(ws, "e-old/new.txt").readText())
    }

    @Test fun publishCompleteFileWithoutOverwriting() {
        val staging = File(tmp, "staging").apply { mkdirs() }
        File(staging, "part").writeText("complete")
        val stat = gate.openRead(staging, "part").use { it.stat }
        File(ws, "inbox").mkdirs()
        File(ws, "inbox/existing").writeText("old")
        assertEquals("file_exists", code { gate.publishNoReplace(staging, "part", stat, ws, "inbox/existing") })
        assertEquals("old", File(ws, "inbox/existing").readText())
        Os.symlink(File(secret, "key.txt").path, File(ws, "inbox/link").path)
        assertEquals("file_exists", code { gate.publishNoReplace(staging, "part", stat, ws, "inbox/link") })
        Os.symlink(File(secret, "missing").path, File(ws, "inbox/dangling").path)
        assertEquals("file_exists", code { gate.publishNoReplace(staging, "part", stat, ws, "inbox/dangling") })
        assertEquals("complete", File(staging, "part").readText())
        gate.publishNoReplace(staging, "part", stat, ws, "inbox/new")
        assertFalse(File(staging, "part").exists())
        gate.openRead(ws, "inbox/new").use { assertEquals("complete", String(it.read(0, 100))) }
    }

    @Test fun publicationPreservesUnicodeNamesAndHasOnlyOneConcurrentWinner() {
        val staging = File(tmp, "staging").apply { mkdirs() }
        val first = File(staging, "原件📄.part").apply { writeText("first") }
        val second = File(staging, "第二份.part").apply { writeText("second") }
        val firstStat = gate.openRead(staging, first.name).use { it.stat }
        val secondStat = gate.openRead(staging, second.name).use { it.stat }
        gate.mkdirs(ws, "inbox")
        val ready = java.util.concurrent.CountDownLatch(2)
        val start = java.util.concurrent.CountDownLatch(1)
        val results = java.util.Collections.synchronizedList(mutableListOf<String>())
        val threads = listOf(first to firstStat, second to secondStat).map { (file, stat) ->
            kotlin.concurrent.thread {
                ready.countDown()
                start.await()
                try {
                    gate.publishNoReplace(staging, file.name, stat, ws, "inbox/合并📄.txt")
                    results += "published"
                } catch (e: SandboxError) { results += e.code }
            }
        }
        assertTrue(ready.await(5, java.util.concurrent.TimeUnit.SECONDS))
        start.countDown()
        threads.forEach { it.join(10_000); assertFalse("Publication thread hung", it.isAlive) }
        assertEquals(listOf("file_exists", "published"), results.sorted())
        gate.openRead(ws, "inbox/合并📄.txt").use {
            assertTrue(String(it.read(0, 100)) in listOf("first", "second"))
            assertEquals(1L, it.stat.nlink)
        }
        assertEquals(1, listOf(first, second).count { it.exists() })
    }

    /** /proc/self/fd 读出的根目录与文件路径同出一源,/data/user/0 与 /data/data 的写法差别不影响判断。 */
    @Test fun realPathsComeFromTheHandle() {
        File(ws, "x.txt").writeText("1")
        gate.openRead(File(context.dataDir, ws.relativeTo(context.dataDir).path), "x.txt").use { assertEquals(1L, it.size) }
    }

    @Test fun regularReplacementPreservesModeAndRejectsAnOldFingerprint() {
        val target = File(ws, "脚本.sh").apply { writeText("echo old\n") }
        Os.chmod(target.path, 0x1E8) // 0750
        val hash = gate.openRead(ws, target.name).use { it.sha256() }
        gate.replaceRegular(ws, target.name, "echo 新内容\n".toByteArray(), hash)
        assertEquals("echo 新内容\n", target.readText())
        assertEquals(0x1E8, Os.stat(target.path).st_mode and 0x1FF)
        assertEquals("file_changed", code { gate.replaceRegular(ws, target.name, byteArrayOf(), hash) })
        assertEquals("echo 新内容\n", target.readText())
        assertTrue(ws.list()!!.none { it.startsWith(".poem-new-") })
    }

    @Test fun regularReplacementRefusesSymlinksAndLeavesOutsideDataIntact() {
        val outside = File(secret, "key.txt")
        Os.symlink(outside.path, File(ws, "sym").path)
        assertEquals("not_a_file", code { gate.replaceRegular(ws, "sym", "bad".toByteArray()) })
        assertEquals("private", outside.readText())
        assertTrue(ws.list()!!.none { it.startsWith(".poem-new-") })
    }

    @Test fun regularReplacementRefusesHardLinksWhereTheSystemAllowsCreatingThem() {
        val outside = File(secret, "key.txt")
        hardLink(File(ws, "hard"), outside)
        assertEquals("linked_file", code { gate.replaceRegular(ws, "hard", "bad".toByteArray()) })
        assertEquals("private", outside.readText())
        assertTrue(ws.list()!!.none { it.startsWith(".poem-new-") })
    }

    @Test fun regularReplacementCreatesNestedUtf8FileAndDetectsDeletedTarget() {
        gate.replaceRegular(ws, "new/中文.txt", "第一行\n第二行".toByteArray())
        val hash = gate.openRead(ws, "new/中文.txt").use { it.sha256() }
        assertEquals("第一行\n第二行", File(ws, "new/中文.txt").readText())
        assertTrue(File(ws, "new/中文.txt").delete())
        assertEquals("file_changed", code { gate.replaceRegular(ws, "new/中文.txt", byteArrayOf(), hash) })
        assertFalse(File(ws, "new/中文.txt").exists())
    }
}
