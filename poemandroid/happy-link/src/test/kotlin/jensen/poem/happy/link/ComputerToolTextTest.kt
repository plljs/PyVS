package jensen.poem.happy.link

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ComputerToolTextTest {
    private fun call(name: String = "tool", status: String = "completed", p: Presentation? = null) =
        Block.ToolCall(id = "t", name = name, status = status, presentation = p)

    @Test fun aCommandIsSaidWithItsFirstLineAndKeepsItsOutput() {
        val l = ComputerToolText.line(call(p = Presentation.Command("ls -la\nmore", "total 0\nfile")))
        assertEquals("Ran ls -la", l.headline)
        assertEquals("total 0\nfile", l.detail)
    }

    @Test fun aRunningCommandSaysRunning() {
        val l = ComputerToolText.line(call(status = "running", p = Presentation.Command("npm test", null)))
        assertEquals("Running npm test", l.headline)
        assertTrue(l.running)
        assertNull(l.detail)
    }

    @Test fun failedIsFlagged() {
        assertTrue(ComputerToolText.line(call(status = "failed", p = Presentation.Command("x", null))).failed)
        assertFalse(ComputerToolText.line(call(p = Presentation.Command("x", null))).failed)
    }

    @Test fun readsAreListedByName() {
        assertEquals("Read a.ts, b.ts", ComputerToolText.line(call(p = Presentation.Exploration.reads("a.ts", "b.ts"))).headline)
    }

    @Test fun mixedExplorationCountsTheRest() {
        val p = Presentation.Exploration(listOf(
            Presentation.Exploration.Operation("read", name = "a.ts"),
            Presentation.Exploration.Operation("search", query = "foo"),
            Presentation.Exploration.Operation("list", target = "src"),
        ))
        assertEquals("Read a.ts and explored 2 more", ComputerToolText.line(call(p = p)).headline)
    }

    @Test fun editsShowTheFileAndTheCounts() {
        val p = Presentation.FileDiff(listOf(Presentation.FileDiff.File("x.ts", "update", 3, 1), Presentation.FileDiff.File("y.ts", "add", 5, null)))
        assertEquals("Edited x.ts +3 −1 and 1 more", ComputerToolText.line(call(p = p)).headline)
        assertEquals("Created n.ts +9", ComputerToolText.line(call(p = Presentation.FileDiff(listOf(Presentation.FileDiff.File("n.ts", "add", 9, null))))).headline)
        assertEquals("Deleted o.ts", ComputerToolText.line(call(p = Presentation.FileDiff(listOf(Presentation.FileDiff.File("o.ts", "delete"))))).headline)
    }

    @Test fun searchAndUserInputAndSpawn() {
        assertEquals("Searched web: kotlin flow", ComputerToolText.line(call(p = Presentation.Search("kotlin flow", "web"))).headline)
        assertEquals("Started a helper (gpt)", ComputerToolText.line(call(p = Presentation.AgentSpawn("gpt"))).headline)
        assertEquals("Started a helper", ComputerToolText.line(call(p = Presentation.AgentSpawn(null))).headline)
    }

    @Test fun anUnknownToolFallsBackToItsNameNotBlank() {
        assertEquals("Read file", ComputerToolText.line(call(name = "read_file")).headline)
        assertEquals("Create issue", ComputerToolText.line(call(name = "mcp__github__create_issue")).headline)
        assertEquals("Tool call", ComputerToolText.line(call(name = "")).headline)
    }

    @Test fun veryLongOutputIsCutAndABlankOneIsNull() {
        val long = ComputerToolText.line(call(p = Presentation.Command("x", "a".repeat(10_000)))).detail!!
        assertTrue(long.length <= 4_001)
        assertTrue(long.endsWith("…"))
        assertNull(ComputerToolText.line(call(p = Presentation.Command("x", "  \n "))).detail)
    }

    @Test fun aHugeCommandLineIsShortenedInTheHeadline() {
        val h = ComputerToolText.line(call(p = Presentation.Command("c".repeat(500), null))).headline
        assertTrue(h.length < 140)
    }
}
