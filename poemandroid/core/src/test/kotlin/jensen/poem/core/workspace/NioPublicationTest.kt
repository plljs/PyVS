package jensen.poem.core.workspace

import java.nio.file.Files
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** Test the host publication primitive directly, independently of unix-only inode attributes. */
class NioPublicationTest {
    @Test fun missingRenameSourceNeverDeletesTheExistingDestination() {
        val root = Files.createTempDirectory("poem-nio-rename-failure")
        try {
            Files.writeString(root.resolve("target.txt"), "keep")
            NioFdSys.openRoot(root.toFile()).use { dir ->
                assertThrows(java.io.IOException::class.java) { NioFdSys.rename(dir, "missing.txt", "target.txt") }
            }
            assertEquals("keep", Files.readString(root.resolve("target.txt")))
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun handlePathsUseTheSameSlashSeparatedFormAsTheFileGate() {
        val root = Files.createTempDirectory("poem-nio-path")
        try {
            Files.writeString(root.resolve("输入.txt"), "data")
            NioFdSys.openRoot(root.toFile()).use { dir ->
                assertEquals(root.toFile().canonicalFile.invariantSeparatorsPath, dir.realPath())
                NioFdSys.openFile(dir, "输入.txt", OpenHow.READ).use { file ->
                    assertEquals(dir.realPath() + "/输入.txt", file.realPath())
                }
            }
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun publishesAcrossDirectoriesWithoutOverwritingAnExistingFile() {
        val root = Files.createTempDirectory("poem-nio-publish")
        try {
            val source = Files.createDirectory(root.resolve("source"))
            val target = Files.createDirectory(root.resolve("target"))
            Files.writeString(source.resolve("输入.txt"), "complete")
            NioFdSys.openRoot(source.toFile()).use { from ->
                NioFdSys.openRoot(target.toFile()).use { to ->
                    NioFdSys.moveNoReplace(from, "输入.txt", to, "结果.txt")
                    assertEquals("complete", Files.readString(target.resolve("结果.txt")))
                    assertFalse(Files.exists(source.resolve("输入.txt")))
                    Files.writeString(source.resolve("next.txt"), "replacement")
                    val error = assertThrows(FdSysException::class.java) {
                        NioFdSys.moveNoReplace(from, "next.txt", to, "结果.txt")
                    }
                    assertEquals(FdSysException.Kind.EXISTS, error.kind)
                    assertEquals("replacement", Files.readString(source.resolve("next.txt")))
                    assertEquals("complete", Files.readString(target.resolve("结果.txt")))
                }
            }
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun concurrentPublicationHasExactlyOneWinnerAndKeepsLosers() {
        val root = Files.createTempDirectory("poem-nio-race")
        val executor = Executors.newFixedThreadPool(4)
        try {
            (0..7).forEach { Files.writeString(root.resolve("$it.tmp"), "payload-$it") }
            NioFdSys.openRoot(root.toFile()).use { dir ->
                val results = executor.invokeAll((0..7).map { index -> Callable {
                    try {
                        NioFdSys.moveNoReplace(dir, "$index.tmp", dir, "published.txt")
                        index to true
                    } catch (e: FdSysException) {
                        assertEquals(FdSysException.Kind.EXISTS, e.kind)
                        index to false
                    }
                } }).map { it.get() }
                val winner = results.single { it.second }.first
                assertEquals("payload-$winner", Files.readString(root.resolve("published.txt")))
                for ((index, won) in results) {
                    assertEquals(!won, Files.exists(root.resolve("$index.tmp")))
                    if (!won) assertEquals("payload-$index", Files.readString(root.resolve("$index.tmp")))
                }
                assertTrue(results.count { !it.second } == 7)
            }
        } finally {
            executor.shutdownNow()
            root.toFile().deleteRecursively()
        }
    }
}
