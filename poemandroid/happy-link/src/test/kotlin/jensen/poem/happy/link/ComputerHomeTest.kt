package jensen.poem.happy.link

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ComputerHomeTest {
    private fun obj(text: String): JsonObject = Json.parseToJsonElement(text).jsonObject

    private fun agent(id: String, status: String = "idle", updated: Long = 1, extra: String = "") =
        """{"id":"$id","workspaceId":"w","status":"$status","version":"1","updatedAt":$updated$extra}"""

    private fun task(id: String, name: String, agent: String?, extra: String = "") =
        """{"id":"$id","name":"$name","version":"1"${agent?.let { ""","agent":$it""" } ?: ""}$extra}"""

    private fun bot(id: String, name: String, agent: String?, extra: String = "") =
        """{"id":"$id","name":"$name","version":"1"${agent?.let { ""","agent":$it""" } ?: ""}$extra}"""

    private fun boot(tasks: List<String> = emptyList(), bots: List<String> = emptyList()) =
        WireDesktopBootstrap(tasks = tasks.map(::obj), bots = bots.map(::obj))

    @Test fun tasksAndBotsBecomeItemsWithTheirAgentIds() {
        val items = ComputerHome.items(boot(
            tasks = listOf(task("t1", "Fix login", agent("a1", updated = 5))),
            bots = listOf(bot("b1", "Chief", agent("a2", updated = 9))),
        ))
        assertEquals(listOf("a2", "a1"), items.map { it.agentId })
        assertEquals(listOf(true, false), items.map { it.isBot })
        assertEquals("Fix login", items.last().title)
    }

    @Test fun newestFirstButOnesWaitingForAnswerComeBefore() {
        val items = ComputerHome.items(boot(tasks = listOf(
            task("t1", "Old waiting", agent("a1", updated = 1, extra = ""","pendingQuestionId":"q1"""")),
            task("t2", "New", agent("a2", updated = 99)),
            task("t3", "Mid", agent("a3", updated = 50)),
        )))
        assertEquals(listOf("a1", "a2", "a3"), items.map { it.agentId })
        assertTrue(items.first().needsYou)
    }

    @Test fun workingIsReported() {
        val items = ComputerHome.items(boot(tasks = listOf(task("t1", "Run", agent("a1", status = "running_tools")))))
        assertTrue(items.single().working)
        assertFalse(ComputerHome.items(boot(tasks = listOf(task("t1", "Run", agent("a1"))))).single().working)
    }

    @Test fun archivedHiddenAndAgentlessAreLeftOut() {
        val items = ComputerHome.items(boot(
            tasks = listOf(
                task("t1", "Archived", agent("a1"), extra = ""","archivedAt":5"""),
                task("t2", "No agent", null),
                task("t3", "Subtask", agent("a3", extra = ""","parentAgentId":"a9"""")),
                task("t4", "Kept", agent("a4")),
            ),
            bots = listOf(bot("b1", "Off", agent("a5"), extra = ""","status":"disabled"""")),
        ))
        assertEquals(listOf("a4"), items.map { it.agentId })
    }

    @Test fun aBlankNameFallsBackToTheAgentTitleThenItsId() {
        val items = ComputerHome.items(boot(tasks = listOf(
            task("t1", "", agent("a1", extra = ""","title":"From agent"""")),
            task("t2", " ", agent("a2")),
        )))
        assertEquals(setOf("From agent", "a2"), items.map { it.title }.toSet())
    }

    @Test fun aBrokenEntryIsSkippedNotFatal() {
        val items = ComputerHome.items(boot(tasks = listOf("""{"id":"t1"}""", task("t2", "Fine", agent("a2")))))
        assertEquals(listOf("a2"), items.map { it.agentId })
    }

    @Test fun emptyBootstrapGivesNothing() {
        assertEquals(emptyList<ComputerChatItem>(), ComputerHome.items(WireDesktopBootstrap()))
    }
}
