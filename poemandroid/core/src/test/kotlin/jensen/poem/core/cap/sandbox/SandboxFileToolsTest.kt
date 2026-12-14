package jensen.poem.core.cap.sandbox

import jensen.poem.core.assembly.toolDispatcher
import jensen.poem.core.model.Part
import jensen.poem.core.run.RunId
import jensen.poem.core.run.RunSpec
import jensen.poem.core.tool.ActionPass
import jensen.poem.core.tool.FakeScreen
import jensen.poem.core.workspace.*
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.io.IOException
import java.nio.channels.FileChannel
import java.nio.file.*
import java.nio.file.attribute.BasicFileAttributes

class SandboxFileToolsTest {
    private val fake = FakeSandbox()
    private val sys = FileTestSys()
    private val sandbox = object : SandboxPort by fake { override val files = WorkspaceFileGate(sys) }
    private val dispatcher by lazy { toolDispatcher(FakeScreen(), sandbox = sandbox, workspace = { "files" }) }
    private fun file(path: String, text: String): File = fake.workspaceDir("files").resolve(path).apply {
        parentFile.mkdirs(); writeText(text)
    }
    private suspend fun call(tool: String, vararg values: Pair<String, Any>): JsonObject {
        val args = buildJsonObject { values.forEach { (key, value) ->
            when (value) {
                is String -> put(key, value)
                is Int -> put(key, value)
                is Boolean -> put(key, value)
                else -> error("unsupported test argument")
            }
        } }
        return dispatcher.execute(Part.ToolCall("f", tool, args.toString()), ActionPass()).content
    }

    @Test fun lineReadsPreserveCrLfUnicodeAndReturnAWholeFileFingerprint() = runTest {
        val text = "第一行\r\n第二行\r\nthird\n"
        file("note.txt", text)
        val r = call("read_file", "path" to "note.txt", "startLine" to 2, "lineCount" to 1)
        assertEquals("第二行\r\n", r.getValue("content").jsonPrimitive.content)
        assertEquals(3, r.getValue("totalLines").jsonPrimitive.int)
        assertEquals(3, r.getValue("nextLine").jsonPrimitive.int)
        assertEquals(FolderFiles.hash(text.toByteArray()), r.getValue("sha256").jsonPrimitive.content)
        val tail = call("read_file", "path" to "note.txt", "startLine" to 3)
        assertEquals("third\n", tail.getValue("content").jsonPrimitive.content)
        assertTrue(tail.getValue("eof").jsonPrimitive.boolean)
    }

    @Test fun longLinesAreClippedAtUtf8BoundariesAndContinueByByteOffset() = runTest {
        file("wide.txt", "中文测试\nnext\n")
        val r = call("read_file", "path" to "wide.txt", "startLine" to 1, "limit" to 7)
        assertEquals("中文", r.getValue("content").jsonPrimitive.content)
        assertEquals(6, r.getValue("nextOffset").jsonPrimitive.int)
        assertTrue(r.getValue("lineTruncated").jsonPrimitive.boolean)
        assertFalse(r.containsKey("nextLine"))
        val rest = call("read_file", "path" to "wide.txt", "offset" to 6)
        assertEquals("测试\nnext\n", rest.getValue("content").jsonPrimitive.content)
    }

    @Test fun emptyAndBeyondEndReadsDoNotInventLines() = runTest {
        file("empty", "")
        val empty = call("read_file", "path" to "empty", "startLine" to 1)
        assertEquals(0, empty.getValue("totalLines").jsonPrimitive.int)
        assertEquals(0, empty.getValue("lineCount").jsonPrimitive.int)
        file("one", "one")
        val beyond = call("read_file", "path" to "one", "startLine" to Int.MAX_VALUE)
        assertEquals("", beyond.getValue("content").jsonPrimitive.content)
        assertTrue(beyond.getValue("eof").jsonPrimitive.boolean)
        assertEquals("invalid_arguments", call("read_file", "path" to "one", "startLine" to 1, "offset" to 0)["error"]!!.jsonPrimitive.content)
    }

    @Test fun editingRequiresTheExactMatchCountAndPreservesWhitespace() = runTest {
        val f = file("edit.txt", "a  b\na  b\n")
        val refused = call("edit_file", "path" to "edit.txt", "old" to "a  b", "new" to "c")
        assertEquals("match_count_mismatch", refused["error"]!!.jsonPrimitive.content)
        assertEquals(2, refused["matches"]!!.jsonPrimitive.int)
        assertEquals("a  b\na  b\n", f.readText())
        val r = call("edit_file", "path" to "edit.txt", "old" to "  ", "new" to "", "count" to 2)
        assertEquals(2, r["replacements"]!!.jsonPrimitive.int)
        assertEquals("ab\nab\n", f.readText())
        assertEquals(FolderFiles.hash(f.readBytes()), r["sha256"]!!.jsonPrimitive.content)
        assertEquals("invalid_arguments", call("edit_file", "path" to "edit.txt", "old" to "", "new" to "x")["error"]!!.jsonPrimitive.content)
    }

    @Test fun staleFingerprintsRefuseBothReplacementAndAppend() = runTest {
        val f = file("stale", "before")
        val hash = call("read_file", "path" to "stale")["sha256"]!!.jsonPrimitive.content
        f.writeText("other task")
        for (tool in listOf("write_file", "edit_file")) {
            val r = if (tool == "write_file") call(tool, "path" to "stale", "content" to "after", "expectedSha256" to hash)
            else call(tool, "path" to "stale", "old" to "other task", "new" to "after", "expectedSha256" to hash)
            assertEquals(tool, "file_changed", r["error"]!!.jsonPrimitive.content)
        }
        val append = call("write_file", "path" to "stale", "content" to " appended", "append" to true, "expectedSha256" to hash)
        assertEquals("file_changed", append["error"]!!.jsonPrimitive.content)
        assertEquals("other task", f.readText())
    }

    @Test fun atomicPublicationPreservesOriginalOnFailureAndRetainsExecutableMode() = runTest {
        val f = file("script.sh", "echo old")
        sys.modes[f.toPath()] = 493 // 0755
        val r = call("write_file", "path" to "script.sh", "content" to "echo new")
        assertEquals(JsonPrimitive(true), r["ok"])
        assertEquals(493, sys.modes[f.toPath()])
        sys.failRename = true
        try { call("write_file", "path" to "script.sh", "content" to "incomplete") } catch (_: IOException) { }
        assertEquals("echo new", f.readText())
        assertFalse(f.parentFile.list()!!.any { it.startsWith(".poem-new-") })
    }

    @Test fun gateChecksHashAgainAfterStaging() {
        val f = file("race", "first")
        val hash = FolderFiles.hash(f.readBytes())
        sys.afterStaging = { f.writeText("changed during staging") }
        val e = assertThrows(SandboxError::class.java) { sandbox.files.replaceRegular(f.parentFile, f.name, "replacement".toByteArray(), hash) }
        assertEquals("file_changed", e.code)
        assertEquals("changed during staging", f.readText())
        assertFalse(f.parentFile.list()!!.any { it.startsWith(".poem-new-") })
    }

    @Test fun listingMatchesZeroOrMoreDirectoriesAndReportsLimits() = runTest {
        file("top.py", "x"); file("nested/deep.py", "x"); file("nested/note.txt", "x")
        val r = call("list_files", "glob" to "**/*.py", "recursive" to true)
        val paths = r["entries"]!!.jsonArray.map { it.jsonObject["path"]!!.jsonPrimitive.content }.toSet()
        assertEquals(setOf("/workspace/top.py", "/workspace/nested/deep.py"), paths)
        assertTrue(r["entries"]!!.jsonArray.all { it.jsonObject.containsKey("mtime") })
        val capped = call("list_files", "recursive" to true, "maxEntries" to 1)
        assertEquals(1, capped["entries"]!!.jsonArray.size)
        assertTrue(capped["truncated"]!!.jsonPrimitive.boolean)
        assertEquals("invalid_arguments", call("list_files", "glob" to "[")["error"]!!.jsonPrimitive.content)
        assertEquals("path_outside_workspace", call("edit_file", "path" to "/opt/poem/skills/guide", "old" to "x", "new" to "y")["error"]!!.jsonPrimitive.content)
    }

    @Test fun directoryLinksAreListedWithoutTraversal() = runTest {
        val root = fake.workspaceDir("files")
        val link = File(root, "link").apply { mkdirs() }
        File(link, "private.txt").writeText("must not be listed")
        sys.reportedLinks.add(link.toPath())
        val r = call("list_files", "recursive" to true)
        assertEquals(1, r["entries"]!!.jsonArray.size)
        assertEquals("link", r["entries"]!!.jsonArray.single().jsonObject["type"]!!.jsonPrimitive.content)
    }

    @Test fun editExpansionIsBoundedAndReadOnlyTasksCannotWrite() = runTest {
        val f = file("many", "a".repeat(30))
        val r = call("edit_file", "path" to "many", "old" to "a", "new" to "b".repeat(1_000_000), "count" to 30)
        assertEquals("file_too_large", r["error"]!!.jsonPrimitive.content)
        assertEquals("a".repeat(30), f.readText())
        val d = toolDispatcher(FakeScreen(), sandbox = sandbox, runSpec = RunSpec(RunId("ro"), "ro", "ro", readOnly = true))
        assertFalse(d.definitions().any { it.name == "edit_file" })
        val denied = d.execute(Part.ToolCall("r", "edit_file", """{"path":"many","old":"a","new":"b","count":30}"""), ActionPass()).content
        assertNotEquals(JsonPrimitive(true), denied["ok"])
        assertEquals("a".repeat(30), f.readText())
    }
}

/** 测试文件工具控制流的可移植后端；手机的链接/句柄竞态仍由 AndroidFdSys 的设备契约测试覆盖。 */
private class FileTestSys : FdSys {
    val modes = mutableMapOf<Path, Int>()
    val reportedLinks = mutableSetOf<Path>()
    var failRename = false
    var afterStaging: (() -> Unit)? = null
    private inner class Fd(val path: Path, private val ch: FileChannel? = null) : OpenFd {
        override fun realPath() = path.toAbsolutePath().normalize().toFile().invariantSeparatorsPath
        override fun stat() = attributes(path) ?: throw FdSysException(FdSysException.Kind.NOT_FOUND)
        override fun channel() = ch ?: error("directory has no channel")
        override fun truncate(size: Long) { channel().truncate(size) }
        override fun close() { ch?.close() }
    }
    private fun path(dir: OpenFd, name: String) = (dir as Fd).path.resolve(name)
    private fun attributes(p: Path): FdStat? {
        if (!Files.exists(p, LinkOption.NOFOLLOW_LINKS)) return null
        val a = Files.readAttributes(p, BasicFileAttributes::class.java, LinkOption.NOFOLLOW_LINKS)
        val kind = when {
            p in reportedLinks || a.isSymbolicLink -> FdStat.Kind.LINK
            a.isDirectory -> FdStat.Kind.DIR
            a.isRegularFile -> FdStat.Kind.FILE
            else -> FdStat.Kind.OTHER
        }
        val identity = a.fileKey()?.hashCode()?.toLong() ?: p.hashCode().toLong()
        return FdStat(kind, 1, a.size(), 1, identity, modes[p] ?: 420, a.lastModifiedTime().toMillis())
    }
    private fun directory(p: Path): OpenFd {
        val st = attributes(p) ?: throw FdSysException(FdSysException.Kind.NOT_FOUND)
        if (st.kind == FdStat.Kind.LINK) throw FdSysException(FdSysException.Kind.LINK)
        if (st.kind != FdStat.Kind.DIR) throw FdSysException(FdSysException.Kind.NOT_DIR)
        return Fd(p)
    }
    override fun openRoot(path: File) = directory(path.toPath())
    override fun openDir(dir: OpenFd, name: String, create: Boolean): OpenFd {
        val p = path(dir, name)
        if (create && !Files.exists(p, LinkOption.NOFOLLOW_LINKS)) Files.createDirectory(p)
        return directory(p)
    }
    override fun openFile(dir: OpenFd, name: String, how: OpenHow): OpenFd {
        val p = path(dir, name)
        val st = attributes(p)
        if (st?.kind == FdStat.Kind.LINK) throw FdSysException(FdSysException.Kind.LINK)
        if (st != null && st.kind != FdStat.Kind.FILE) throw FdSysException(FdSysException.Kind.NOT_FILE)
        val opts = when (how) {
            OpenHow.READ -> arrayOf(StandardOpenOption.READ)
            OpenHow.CREATE_NEW -> arrayOf(StandardOpenOption.WRITE, StandardOpenOption.CREATE_NEW)
            OpenHow.WRITE -> arrayOf(StandardOpenOption.WRITE, StandardOpenOption.CREATE)
            OpenHow.APPEND -> arrayOf(StandardOpenOption.WRITE, StandardOpenOption.APPEND, StandardOpenOption.CREATE)
        }
        return try { Fd(p, FileChannel.open(p, *opts)) }
        catch (e: NoSuchFileException) { throw FdSysException(FdSysException.Kind.NOT_FOUND, e) }
        catch (e: FileAlreadyExistsException) { throw FdSysException(FdSysException.Kind.EXISTS, e) }
    }
    override fun lstat(dir: OpenFd, name: String) = attributes(path(dir, name))
    override fun readlink(dir: OpenFd, name: String): String? = null
    override fun list(dir: OpenFd) = Files.list((dir as Fd).path).use { s -> s.map { it.fileName.toString() }.toList() }
    override fun remove(dir: OpenFd, name: String) { Files.deleteIfExists(path(dir, name)) }
    override fun rename(dir: OpenFd, from: String, to: String) {
        if (failRename) throw IOException("simulated publication failure")
        val source = path(dir, from)
        val target = path(dir, to)
        Files.move(source, target, StandardCopyOption.REPLACE_EXISTING)
        modes.remove(source)?.let { modes[target] = it }
    }
    override fun symlink(dir: OpenFd, name: String, target: String) = error("not used by these tests")
    override fun chmod(fd: OpenFd, mode: Int) {
        modes[(fd as Fd).path] = mode
        afterStaging?.also { afterStaging = null }?.invoke()
    }
    override fun chmodAt(dir: OpenFd, name: String, mode: Int) { modes[path(dir, name)] = mode }
}
