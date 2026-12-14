package jensen.poem.storage

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread

class AtomicFilesTest {
    @get:Rule val tmp = TemporaryFolder()

    @Test fun concurrentReadersOnlySeeWholeSnapshots() {
        val target = tmp.newFile("state.json")
        val snapshots = listOf("old".repeat(1024), "new".repeat(1024))
        target.writeText(snapshots[0])
        val running = AtomicBoolean(true)
        val failure = AtomicReference<Throwable?>()
        val reader = thread {
            while (running.get()) {
                try {
                    check(String(java.nio.file.Files.readAllBytes(target.toPath()), Charsets.UTF_8) in snapshots)
                } catch (_: java.nio.file.AccessDeniedException) {
                    // Windows can deny a new reader while the atomic rename owns the target.
                } catch (e: Throwable) { failure.compareAndSet(null, e) }
                Thread.sleep(1)
            }
        }
        try {
            repeat(40) { n ->
                val source = File(tmp.root, "state.tmp").apply { writeText(snapshots[n % 2]) }
                AtomicFiles.replace(source, target)
                assertFalse(source.exists())
            }
        } finally { running.set(false); reader.join(5000) }
        assertFalse(reader.isAlive)
        failure.get()?.let { throw AssertionError("Invalid snapshot during replacement", it) }
    }

    @Test fun failedReplacementKeepsTheLastDurableSnapshot() {
        val target = tmp.newFile("state.json").apply { writeText("keep") }
        try {
            AtomicFiles.replace(File(tmp.root, "missing"), target)
            fail("Missing source must fail")
        } catch (_: java.io.IOException) { }
        assertEquals("keep", target.readText())
    }
}
