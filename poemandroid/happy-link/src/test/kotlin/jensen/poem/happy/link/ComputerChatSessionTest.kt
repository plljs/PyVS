package jensen.poem.happy.link

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun message(id: String, at: Long, role: String = "agent", text: String = "hi") =
    """{"id":"$id","role":"$role","createdAt":$at,"content":[{"type":"text","text":"$text"}]}"""

@OptIn(ExperimentalCoroutinesApi::class)
class ComputerChatSessionTest {
    private fun obj(text: String): JsonObject = Json.parseToJsonElement(text).jsonObject

    /** 记下每次请求、按路径回话的假电脑。 */
    private class FakeAgent {
        val calls = mutableListOf<Triple<String, String, JsonElement?>>()
        var question: String = "null"
        var failSend: Int? = null
        var failBootstrap = 0
        /** 启动信息里带不带 mode(带的话发消息用它),以及电脑配置里的默认值。 */
        var bootMode: String? = null
        var configDefaults: String? = null

        val request: AgentRequest = { method, path, body, _ ->
            calls += Triple(method, path, body)
            fun ok(json: String) = TransportResponse(200, mapOf("content-type" to "application/json"), json.toByteArray())
            when {
                method == "GET" && path.endsWith("/bootstrap") -> {
                    if (failBootstrap > 0) { failBootstrap--; throw AgentConnectionException(AgentConnectionException.Reason.Unavailable) }
                    ok("""{"agent":{"id":"a1","status":"idle","title":"T"},"cursor":"c0","pending":[]${bootMode?.let { ""","mode":$it""" } ?: ""}}""")
                }
                method == "GET" && path == "/v0/config" -> ok("""{"config":{"defaults":${configDefaults ?: "null"},"providers":{},"models":{}}}""")
                method == "GET" && path.contains("/messages") -> ok(
                    """{"hasMore":false,"runs":[{"id":"r1","status":"completed","startedAt":1,"endedAt":2,"messages":[{"id":"h1","role":"user","createdAt":1,"content":[{"type":"text","text":"old"}]}]}]}""",
                )
                method == "GET" && path.endsWith("/question") -> ok("""{"question":$question}""")
                method == "POST" && path.endsWith("/send") -> failSend?.let { TransportResponse(it, emptyMap(), """{"code":"x","error":"nope"}""".toByteArray()) }
                    ?: ok("""{"message":${message("m1", 9, "user", "go")}}""")
                method == "POST" && path.endsWith("/abort") -> ok("{}")
                method == "POST" && path.contains("/answer") -> failSend?.let { TransportResponse(it, emptyMap(), """{"code":"late","error":"late"}""".toByteArray()) } ?: ok("{}")
                else -> TransportResponse(404, emptyMap(), "{}".toByteArray())
            }
        }
    }

    /** 事件流:测试往 [feed] 里放字节,[close] 结束这条流(模拟断线)。 */
    private class FakeStream {
        private val chunks = Channel<ByteArray>(Channel.UNLIMITED)
        suspend fun open(): TransportStream = TransportStream.open(object : ByteSource {
            private var headSent = false
            override suspend fun read(): ByteArray {
                if (!headSent) { headSent = true; return "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n".toByteArray() }
                return chunks.receiveCatching().getOrNull() ?: ByteArray(0)
            }
            override fun close() { chunks.close() }
        })
        fun feed(type: String, payload: String, cursor: String) {
            val body = """{"cursor":"$cursor","type":"$type","payload":$payload}"""
            chunks.trySend("id: $cursor\nevent: $type\ndata: $body\n\n".toByteArray())
        }
        fun hello(gap: Boolean = false) { chunks.trySend("event: hello\ndata: {\"cursor\":\"c0\",\"gap\":$gap,\"resumed\":true,\"daemonId\":\"d\"}\n\n".toByteArray()) }
        fun close() { chunks.close() }
    }

    private val mode = Mode("p", "m", "medium", null, "auto")

    private fun TestScope.session(agent: FakeAgent, streams: ArrayDeque<FakeStream>, opened: MutableList<String?> = mutableListOf()) =
        ComputerChatSession(
            "a1", ConversationApi(agent.request),
            events = { after -> opened += after; streams.removeFirst().open() },
            scope = backgroundScope, clock = { 100 }, newId = { "id1" }, backoffMillis = { 10 },
        )

    @Test fun readsHistoryThenFollowsTheStream() = runTest {
        val agent = FakeAgent()
        val stream = FakeStream()
        val s = session(agent, ArrayDeque(listOf(stream)))
        s.start(); runCurrent()
        assertEquals(ComputerLink.Online, s.link.value)
        assertEquals(listOf("h1"), s.state.value.messages.map { it.id })
        assertTrue(s.state.value.loaded)
        stream.hello()
        stream.feed("message.created", """{"message":${message("n1", 20, text = "live")}}""", "c1")
        runCurrent()
        assertEquals(listOf("h1", "n1"), s.state.value.messages.map { it.id })
    }

    @Test fun reconnectsFromTheLastCursorAfterTheStreamDrops() = runTest {
        val agent = FakeAgent()
        val first = FakeStream(); val second = FakeStream()
        val opened = mutableListOf<String?>()
        val s = session(agent, ArrayDeque(listOf(first, second)), opened)
        s.start(); runCurrent()
        first.feed("message.created", """{"message":${message("n1", 20)}}""", "c7")
        runCurrent()
        first.close()
        runCurrent()
        // 关流在真实的 IO 线程上做(TransportStream.close),虚拟时间不会等它:让出真实时间给它
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) { kotlinx.coroutines.delay(200) }
        // 流断了:先退避(10ms),再从上次读到的游标接着读
        advanceTimeBy(50); runCurrent()
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) { kotlinx.coroutines.delay(200) }
        runCurrent()
        assertEquals(listOf("c0", "c7"), opened)
        assertEquals(ComputerLink.Online, s.link.value)
    }

    @Test fun aRevokedDeviceStopsRetrying() = runTest {
        val opened = mutableListOf<String?>()
        val api = ConversationApi { _, _, _, _ -> TransportResponse(401, emptyMap(), ByteArray(0)) }
        val s = ComputerChatSession("a1", api, { opened += it; FakeStream().open() }, backgroundScope, backoffMillis = { 10 })
        s.start(); runCurrent()
        assertEquals(ComputerLink.Revoked, s.link.value)
        advanceTimeBy(1_000); runCurrent()
        // 被撤销后不再重试,也没有去开事件流
        assertEquals(ComputerLink.Revoked, s.link.value)
        assertEquals(emptyList<String?>(), opened)
    }

    @Test fun anUnreachableComputerGoesOfflineAndRetries() = runTest {
        val agent = FakeAgent().also { it.failBootstrap = 1 }
        val stream = FakeStream()
        val s = session(agent, ArrayDeque(listOf(stream)))
        s.start(); runCurrent()
        assertEquals(ComputerLink.Offline, s.link.value)
        advanceTimeBy(50); runCurrent()
        assertEquals(ComputerLink.Online, s.link.value)
    }

    @Test fun sendShowsTheMessageAtOnceAndSendsItUnderOneId() = runTest {
        val agent = FakeAgent()
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        s.send("  go  ", mode)
        val mine = s.state.value.messages.last { it.id == "id1" }
        assertEquals("go", mine.text)
        assertEquals(setOf("id1"), s.state.value.sending)
        val sent = agent.calls.last { it.second.endsWith("/send") }.third.toString()
        assertTrue(sent, sent.contains("\"id\":\"id1\"") && sent.contains("\"text\":\"go\""))
    }

    @Test fun theSessionsModeComesFromTheComputersBootstrap() = runTest {
        val agent = FakeAgent().also { it.bootMode = """{"providerId":"p","modelId":"m","effort":"high","serviceTier":null,"permissionMode":"read_only"}""" }
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        assertNull(s.mode.value)
        s.start(); runCurrent()
        assertEquals("read_only", s.mode.value?.permissionMode)
        assertEquals("high", s.mode.value?.effort)
    }

    @Test fun withoutABootstrapModeItFallsBackToTheConfigDefault() = runTest {
        val agent = FakeAgent().also { it.configDefaults = """{"providerId":"cp","modelId":"cm","effort":"low","permissionMode":"auto"}""" }
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        assertEquals("cm", s.mode.value?.modelId)
        assertEquals("auto", s.mode.value?.permissionMode)
    }

    @Test fun withNoModeAnywhereItStaysNullSoTheScreenWontSend() = runTest {
        val s = session(FakeAgent(), ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        assertNull(s.mode.value)
    }

    @Test fun anEmptyMessageIsNotSent() = runTest {
        val agent = FakeAgent()
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        s.send("   ", mode)
        assertTrue(agent.calls.none { it.second.endsWith("/send") })
    }

    @Test fun aRefusedSendKeepsTheMessageAndSaysWhy() = runTest {
        val agent = FakeAgent().also { it.failSend = 500 }
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        s.send("go", mode)
        assertEquals("nope", s.state.value.failure)
        assertEquals(setOf("id1"), s.state.value.sending)
    }

    @Test fun abortCallsTheComputer() = runTest {
        val agent = FakeAgent()
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        s.abort()
        assertTrue(agent.calls.any { it.first == "POST" && it.second.endsWith("/abort") })
    }

    @Test fun anOpenQuestionIsReadAtStartAndAnsweringClosesIt() = runTest {
        val agent = FakeAgent().also { it.question = """{"id":"q1","status":"pending","questions":[{"id":"p","question":"Run?","options":[{"label":"Allow"},{"label":"Deny"}]}],"permissionRequest":{"server":"shell"}}""" }
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        assertTrue(s.state.value.question!!.isPermission)
        s.answer("q1", mapOf("p" to listOf("Allow")))
        assertNull(s.state.value.question)
        val body = agent.calls.last { it.second.contains("/answer") }.third.toString()
        assertTrue(body, body.contains("\"Allow\""))
    }

    @Test fun aLateAnswerIsNotAFailure() = runTest {
        val agent = FakeAgent().also {
            it.question = """{"id":"q1","status":"pending","questions":[{"id":"p","question":"?"}]}"""
            it.failSend = 409
        }
        val s = session(agent, ArrayDeque(listOf(FakeStream())))
        s.start(); runCurrent()
        s.answer("q1", mapOf("p" to listOf("x")))
        assertNull(s.state.value.failure)
        assertNull(s.state.value.question)
    }

    @Test fun eventsForOtherConversationsAreIgnored() = runTest {
        val agent = FakeAgent()
        val stream = FakeStream()
        val s = session(agent, ArrayDeque(listOf(stream)))
        s.start(); runCurrent()
        stream.feed("message.created", """{"agentId":"other","message":${message("x", 30)}}""", "c1")
        runCurrent()
        assertEquals(listOf("h1"), s.state.value.messages.map { it.id })
    }

    @Test fun aGapInTheJournalReadsTheNewestPageAgain() = runTest {
        val agent = FakeAgent()
        val stream = FakeStream()
        val s = session(agent, ArrayDeque(listOf(stream)))
        s.start(); runCurrent()
        val before = agent.calls.count { it.second.contains("/messages") }
        stream.hello(gap = true)
        runCurrent()
        assertEquals(before + 1, agent.calls.count { it.second.contains("/messages") })
    }
}
