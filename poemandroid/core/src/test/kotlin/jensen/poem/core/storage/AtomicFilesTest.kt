package jensen.poem.core.storage

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread

class AtomicFilesTest {
    @get:Rule val tmp = TemporaryFolder()

    @Test fun textAndBinarySnapshotsReplaceExistingContentsAndCleanStaging() {
        val target = tmp.root.resolve("state.json")
        AtomicFiles.write(target, "中文\n旧状态")
        assertEquals("中文\n旧状态", target.readText())
        val bytes = byteArrayOf(0, 1, -1, 42)
        AtomicFiles.write(target, bytes, durable = false)
        assertArrayEquals(bytes, target.readBytes())
        AtomicFiles.write(target, "")
        assertEquals(0L, target.length())
        assertEquals(listOf("state.json"), tmp.root.list()!!.toList())
    }

    @Test fun failedPublicationKeepsExistingEntryAndRemovesOnlyItsStagingFile() {
        val target = tmp.newFolder("state.json")
        target.resolve("previous").writeText("keep")
        val unrelated = tmp.root.resolve("another-writer.tmp").apply { writeText("also keep") }
        try {
            AtomicFiles.write(target, "replacement")
            fail("A nonempty directory cannot become a state file")
        } catch (_: IOException) { }
        assertEquals("keep", target.resolve("previous").readText())
        assertEquals("also keep", unrelated.readText())
        assertEquals(setOf("state.json", "another-writer.tmp"), tmp.root.list()!!.toSet())
    }

    @Test fun missingParentsRemainACallerError() {
        val parent = tmp.root.resolve("missing")
        try {
            AtomicFiles.write(parent.resolve("state.json"), "new")
            fail("Parent creation belongs to the caller")
        } catch (_: IOException) { }
        assertFalse(parent.exists())
    }

    @Test fun concurrentWritersNeverShareStagingOrPublishPartialRecords() {
        val target = tmp.root.resolve("state.json")
        val records = List(4) { "writer-$it:".repeat(4096) }
        val start = CountDownLatch(1)
        val failure = AtomicReference<Throwable?>()
        val writers = records.map { record -> thread {
            try {
                start.await()
                repeat(8) { AtomicFiles.write(target, record, durable = false) }
            } catch (e: Throwable) { failure.compareAndSet(null, e) }
        } }
        start.countDown()
        writers.forEach { it.join(10_000) }
        assertFalse(writers.any { it.isAlive })
        failure.get()?.let { throw AssertionError("Concurrent publication failed", it) }
        assertTrue(target.readText() in records)
        assertEquals(listOf("state.json"), tmp.root.list()!!.toList())
    }
}
