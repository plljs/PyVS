package jensen.poem.happy.link

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ComputerChatReducerTest {
    private fun obj(text: String): JsonObject = Json.parseToJsonElement(text).jsonObject
    private fun ev(type: String, payload: String) = AgentEvent("c", type, obj(payload))

    private fun msg(id: String, at: Long, role: String = "agent", text: String = "hi") =
        """{"id":"$id","role":"$role","createdAt":$at,"content":[{"type":"text","text":"$text"}]}"""

    private fun agent(status: String = "idle") = ConversationAgent.parse(obj("""{"id":"a1","status":"$status","title":"Fix bug"}"""))!!

    @Test fun authoritativeSnapshotRemovesRolledBackMessagesAndPreservesUnconfirmedSends() {
        val r = ComputerChatReducer()
        r.put(Message.parse(obj(msg("rolled-back", 10)))!!)
        r.optimistic(Message.parse(obj(msg("confirmed", 20, role = "user")))!!)
        r.optimistic(Message.parse(obj(msg("pending", 30, role = "user")))!!)
        r.running(true)
        r.replaceHistory(listOf(Message.parse(obj(msg("confirmed", 20, role = "user", text = "saved")))!!))
        assertEquals(listOf("confirmed", "pending"), r.state.messages.map { it.id })
        assertEquals(setOf("pending"), r.state.sending)
        assertEquals("saved", r.state.messages.first().text)
        assertFalse(r.state.running)
        assertTrue(r.state.loaded)
    }

    @Test fun messagesAreOrderedByTimeThenId() {
        val r = ComputerChatReducer()
        r.event(ev("message.created", """{"message":${msg("b", 20)}}"""))
        r.event(ev("message.created", """{"message":${msg("a", 10)}}"""))
        r.event(ev("message.created", """{"message":${msg("c", 20)}}"""))
        assertEquals(listOf("a", "b", "c"), r.state.messages.map { it.id })
    }

    @Test fun aRepeatedCreatedReplacesInsteadOfDuplicating() {
        val r = ComputerChatReducer()
        r.event(ev("message.created", """{"message":${msg("a", 10, text = "one")}}"""))
        r.event(ev("message.created", """{"message":${msg("a", 10, text = "two")}}"""))
        assertEquals(1, r.state.messages.size)
        assertEquals("two", r.state.messages.single().text)
    }

    @Test fun deltasGrowTheTextAndAMisplacedOneIsIgnored() {
        val r = ComputerChatReducer()
        r.event(ev("message.created", """{"message":${msg("a", 10, text = "Hel")}}"""))
        r.event(ev("message.delta", """{"messageId":"a","blockIndex":0,"offset":3,"append":"lo"}"""))
        assertEquals("Hello", r.state.messages.single().text)
        // 漏了一段(offset 对不上):不拼出错的文字
        r.event(ev("message.delta", """{"messageId":"a","blockIndex":0,"offset":99,"append":"X"}"""))
        assertEquals("Hello", r.state.messages.single().text)
    }

    @Test fun aDeltaForAMessageWeNeverSawChangesNothing() {
        val r = ComputerChatReducer()
        r.event(ev("message.delta", """{"messageId":"ghost","blockIndex":0,"append":"x"}"""))
        assertEquals(emptyList<Message>(), r.state.messages)
    }

    @Test fun deletedMessagesGo() {
        val r = ComputerChatReducer()
        r.event(ev("message.created", """{"message":${msg("a", 10)}}"""))
        r.event(ev("message.deleted", """{"messageId":"a"}"""))
        assertEquals(emptyList<Message>(), r.state.messages)
    }

    @Test fun runStartAndFinishFlipRunning() {
        val r = ComputerChatReducer()
        r.bootstrap(Bootstrap(agent(), null, null, emptyList(), null))
        assertFalse(r.state.running)
        r.event(ev("run.started", """{"run":{"id":"r1"}}"""))
        assertTrue(r.state.running)
        r.event(ev("run.finished", """{"run":{"id":"r1"}}"""))
        assertFalse(r.state.running)
        assertEquals("idle", r.state.agent?.status)
    }

    @Test fun agentUpdatedMergesChanges() {
        val r = ComputerChatReducer()
        r.bootstrap(Bootstrap(agent(), null, null, emptyList(), null))
        r.event(ev("agent.updated", """{"changes":{"status":"working","title":"New"}}"""))
        assertTrue(r.state.running)
        assertEquals("New", r.state.title)
    }

    @Test fun aPendingQuestionShowsAndIsClearedWhenAnsweredElsewhere() {
        val r = ComputerChatReducer()
        r.event(ev("question.created", """{"question":{"id":"q1","status":"pending","questions":[{"id":"p","question":"Run rm?","options":[{"label":"Yes"},{"label":"No"}]}],"permissionRequest":{"server":"shell"}}}"""))
        val q = r.state.question!!
        assertTrue(q.isPermission)
        assertEquals(listOf("Yes", "No"), q.prompts.single().options.map { it.label })
        r.event(ev("question.updated", """{"questionId":"q1","changes":{"status":"answered"}}"""))
        assertNull(r.state.question)
    }

    @Test fun aQuestionThatIsNotPendingIsNotShown() {
        val r = ComputerChatReducer()
        r.event(ev("question.created", """{"question":{"id":"q1","status":"answered","questions":[]}}"""))
        assertNull(r.state.question)
    }

    @Test fun anotherQuestionsUpdateDoesNotClearTheOpenOne() {
        val r = ComputerChatReducer()
        r.event(ev("question.created", """{"question":{"id":"q1","status":"pending","questions":[{"id":"p","question":"?"}]}}"""))
        r.event(ev("question.updated", """{"questionId":"other","changes":{"status":"answered"}}"""))
        assertEquals("q1", r.state.question?.id)
    }

    @Test fun anOptimisticMessageIsSendingUntilTheComputerEchoesIt() {
        val r = ComputerChatReducer()
        r.optimistic(Message("m1", "user", 5, listOf(Block.Text("go"))))
        assertEquals(setOf("m1"), r.state.sending)
        r.event(ev("message.created", """{"message":${msg("m1", 6, role = "user", text = "go")}}"""))
        assertEquals(emptySet<String>(), r.state.sending)
        assertEquals(1, r.state.messages.size)
    }

    @Test fun historyLoadsAndSetsHasMore() {
        val r = ComputerChatReducer()
        val page = MessagesPage.parse(obj("""{"hasMore":true,"runs":[{"id":"r1","status":"completed","startedAt":1,"endedAt":2,"messages":[${msg("a", 1)},${msg("b", 2)}]}]}"""))!!
        r.history(page)
        assertTrue(r.state.loaded)
        assertTrue(r.state.hasMore)
        assertEquals(listOf("a", "b"), r.state.messages.map { it.id })
    }

    @Test fun olderHistoryDoesNotChangeRunning() {
        val r = ComputerChatReducer()
        r.event(ev("run.started", """{"run":{"id":"r2"}}"""))
        val older = MessagesPage.parse(obj("""{"hasMore":false,"runs":[{"id":"r1","status":"completed","endedAt":2,"messages":[${msg("a", 1)}]}]}"""))!!
        r.history(older, older = true)
        assertTrue(r.state.running)
    }

    @Test fun unknownEventsAreIgnored() {
        val r = ComputerChatReducer()
        val before = r.state
        r.event(ev("something.new", """{"x":1}"""))
        assertEquals(before, r.state)
    }

    @Test fun failureIsShownOnceThenCleared() {
        val r = ComputerChatReducer()
        r.failed("offline")
        assertEquals("offline", r.state.failure)
        r.failureShown()
        assertNull(r.state.failure)
    }
}
