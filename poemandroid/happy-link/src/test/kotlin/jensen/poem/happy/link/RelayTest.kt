package jensen.poem.happy.link

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RelayTest {
    // ---- 消息映射(格式对着电脑端 envelope.rs / permission.rs) ---------------------------------

    private fun agent(turn: String, ev: JsonObject, time: Long = 10, id: String = "x$time") = buildJsonObject {
        put("role", "session")
        put("content", buildJsonObject {
            put("id", id); put("time", time); put("role", "agent"); put("turn", turn); put("ev", ev)
        })
    }

    private fun ev(t: String, build: kotlinx.serialization.json.JsonObjectBuilder.() -> Unit = {}) = buildJsonObject { put("t", t); build() }

    @Test fun aTurnBecomesOneAgentMessageThatGrows() {
        val m = RelayMapper()
        assertTrue(m.feed(agent("t1", ev("turn-start")), "a", 0).running == true)
        m.feed(agent("t1", ev("text") { put("text", "Hello ") }), "b", 0)
        val fed = m.feed(agent("t1", ev("text") { put("text", "world") }, 11), "c", 0)
        val message = fed.messages.single()
        assertEquals("turn-t1", message.id)
        assertEquals(listOf("Hello world"), message.content.filterIsInstance<Block.Text>().map { it.text })
        assertTrue(m.running)
        assertEquals(false, m.feed(agent("t1", ev("turn-end") { put("status", "completed") }), "d", 0).running)
        assertFalse(m.running)
    }

    @Test fun toolCallsRunThenFinish() {
        val m = RelayMapper()
        m.feed(agent("t1", ev("turn-start")), "a", 0)
        val started = m.feed(agent("t1", ev("tool-call-start") {
            put("call", "c1"); put("name", "Bash"); put("title", "Bash"); put("description", "")
            put("args", buildJsonObject { put("command", "ls -la") })
        }), "b", 0)
        val call = started.messages.single().content.filterIsInstance<Block.ToolCall>().single()
        assertEquals("running", call.status)
        assertEquals(Presentation.Command("ls -la", null), call.presentation)
        val ended = m.feed(agent("t1", ev("tool-call-end") { put("call", "c1") }), "c", 0)
        assertEquals("completed", ended.messages.single().content.filterIsInstance<Block.ToolCall>().single().status)
    }

    @Test fun streamedTextMergesWithoutCrossingThinkingOrTools() {
        val m = RelayMapper()
        fun feed(text: String, thinking: Boolean = false) = m.feed(agent("t1", ev("text") {
            put("text", text); put("thinking", thinking)
        }), "delta-$text", 0)
        feed("你")
        val first = feed("好🌏").messages.single()
        assertEquals(listOf(Block.Text("你好🌏")), first.content)
        feed("想", true)
        feed("好了", true)
        val after = feed("回答").messages.single()
        assertEquals(listOf(Block.Text("你好🌏"), Block.Reasoning("想好了"), Block.Text("回答")), after.content)
        // Earlier snapshots must not change as more chunks arrive.
        assertEquals(listOf(Block.Text("你好🌏")), first.content)
    }

    @Test fun aFailedTurnDoesNotLeaveToolsSpinning() {
        val m = RelayMapper()
        m.feed(agent("t1", ev("turn-start")), "a", 0)
        m.feed(agent("t1", ev("tool-call-start") { put("call", "c1"); put("name", "Write"); put("args", buildJsonObject {}) }), "b", 0)
        val fed = m.feed(agent("t1", ev("turn-end") { put("status", "cancelled") }), "c", 0)
        assertEquals("failed", fed.messages.single().content.filterIsInstance<Block.ToolCall>().single().status)
    }

    @Test fun thinkingIsKeptApartFromAnswerText() {
        val m = RelayMapper()
        m.feed(agent("t1", ev("turn-start")), "a", 0)
        val fed = m.feed(agent("t1", ev("text") { put("text", "hmm"); put("thinking", true) }), "b", 0)
        assertEquals(1, fed.messages.single().content.filterIsInstance<Block.Reasoning>().size)
        assertTrue(fed.messages.single().content.filterIsInstance<Block.Text>().isEmpty())
    }

    @Test fun userTextFromThePhoneComesBackAsAUserMessage() {
        val m = RelayMapper()
        val body = buildJsonObject {
            put("role", "user"); put("content", buildJsonObject { put("type", "text"); put("text", "run the tests") })
        }
        val fed = m.feed(body, "local-1", 5)
        val message = fed.messages.single()
        // 用 localId 当 id:和发送时先显示的那条是同一条,不会出现两条
        assertEquals("local-1", message.id)
        assertEquals("user", message.role)
        assertEquals("run the tests", message.text)
    }

    private fun agentFor(target: String?, turn: String, ev: JsonObject) = buildJsonObject {
        put("role", "session")
        put("content", buildJsonObject {
            put("id", "x"); put("time", 1); put("role", "agent"); put("turn", turn); put("ev", ev)
            target?.let { put("target", it) }
        })
    }

    @Test fun twoTargetsSharingOneCarrierEachGetOnlyTheirOwnEvents() {
        val a = RelayMapper("A")
        val b = RelayMapper("B")
        val evA = agentFor("A", "ta", ev("text") { put("text", "for A") })
        val evB = agentFor("B", "tb", ev("text") { put("text", "for B") })
        assertEquals("for A", a.feed(evA, "1", 0).messages.single().text)
        assertTrue(a.feed(evB, "2", 0).messages.isEmpty())
        assertEquals("for B", b.feed(evB, "3", 0).messages.single().text)
        assertTrue(b.feed(evA, "4", 0).messages.isEmpty())
    }

    @Test fun untargetedAgentEventsKeepTheOldBehaviour() {
        val legacy = agentFor(null, "t1", ev("text") { put("text", "old") })
        assertEquals("old", RelayMapper().feed(legacy, "1", 0).messages.single().text)
        assertEquals("old", RelayMapper("A").feed(legacy, "1", 0).messages.single().text)
    }

    @Test fun userEchoIsFilteredByMetaTarget() {
        fun user(target: String?) = buildJsonObject {
            put("role", "user"); put("content", buildJsonObject { put("type", "text"); put("text", "hi") })
            target?.let { put("meta", buildJsonObject { put("target", it) }) }
        }
        assertEquals(1, RelayMapper("A").feed(user("A"), "l", 0).messages.size)
        assertTrue(RelayMapper("B").feed(user("A"), "l", 0).messages.isEmpty())
        assertTrue(RelayMapper().feed(user("A"), "l", 0).messages.isEmpty())
        assertEquals(1, RelayMapper().feed(user(null), "l", 0).messages.size)
        assertTrue(RelayMapper("A").feed(user(null), "l", 0).messages.isEmpty())
    }

    @Test fun toolOutputSummaryShowsUpOnTheFinishedCall() {
        val m = RelayMapper()
        m.feed(agent("t1", ev("turn-start")), "a", 0)
        m.feed(agent("t1", ev("tool-call-start") { put("call", "c1"); put("name", "Bash"); put("args", buildJsonObject { put("command", "ls") }) }), "b", 0)
        val done = m.feed(agent("t1", ev("tool-call-end") { put("call", "c1"); put("output", "a.txt\nb.txt") }), "c", 0)
        val call = done.messages.single().content.filterIsInstance<Block.ToolCall>().single()
        assertEquals(Presentation.Command("ls", "a.txt\nb.txt"), call.presentation)
        assertTrue(ComputerToolText.line(call).detail!!.contains("a.txt\nb.txt"))
        assertTrue(ComputerToolText.line(call).detail!!.contains("ls"))

        m.feed(agent("t1", ev("tool-call-start") { put("call", "c2"); put("name", "Grep"); put("args", buildJsonObject {}) }), "d", 0)
        val grep = m.feed(agent("t1", ev("tool-call-end") { put("call", "c2"); put("output", "hit") }), "e", 0)
        val c2 = grep.messages.single().content.filterIsInstance<Block.ToolCall>().last()
        assertEquals("hit", ComputerToolText.line(c2).detail)
    }

    @Test fun sessionStartGivesTheTitleAndUnknownEventsAreIgnored() {
        val m = RelayMapper()
        assertEquals("proj", m.feed(agent("t0", ev("start") { put("title", "proj") }), "a", 0).title)
        assertTrue(m.feed(agent("t0", ev("from-the-future")), "b", 0).messages.isEmpty())
        assertTrue(m.feed(JsonPrimitive("junk"), "c", 0).messages.isEmpty())
    }

    // ---- 批准卡片(格式对着电脑端 permission.rs 的 agentState) ---------------------------------

    private fun state(vararg requests: Triple<String, String, Long>) = buildJsonObject {
        put("requests", buildJsonObject {
            requests.forEach { (id, tool, at) ->
                put(id, buildJsonObject {
                    put("tool", tool); put("createdAt", at)
                    put("arguments", buildJsonObject { put("command", "rm -rf build") })
                })
            }
        })
        put("completedRequests", buildJsonObject {})
    }

    @Test fun aPendingRequestBecomesAnAllowDenyCard() {
        val q = RelayPermissions.pending(state(Triple("r1", "Bash", 5)))!!
        assertEquals("r1", q.id)
        assertTrue(q.isPermission)
        assertEquals("rm -rf build", q.context)
        assertEquals(listOf("Allow", "Deny"), q.prompts.single().options.map { it.label })
    }

    private fun guiState(vararg decisions: String, sessionId: String = "s1") = buildJsonObject {
        put("requests", buildJsonObject {
            put("g1", buildJsonObject {
                put("tool", "Write"); put("createdAt", 1)
                put("arguments", buildJsonObject {
                    put("origin", "gui"); put("requestId", "g1"); put("sessionId", sessionId)
                    put("decisions", kotlinx.serialization.json.JsonArray(decisions.map { kotlinx.serialization.json.JsonPrimitive(it) }))
                })
            })
            put("g2", buildJsonObject {
                put("tool", "Bash"); put("createdAt", 2)
                put("arguments", buildJsonObject { put("origin", "gui"); put("requestId", "g2") })
            })
        })
        put("completedRequests", buildJsonObject {})
    }

    @Test fun aGuiPermissionShowsEveryDecisionTheComputerOffers() {
        val q = RelayPermissions.pending(guiState("allow", "allow_session", "always_allow", "deny"))!!
        assertTrue(q.fromGui)
        assertEquals(listOf("allow", "allow_session", "always_allow", "deny"), q.prompts.single().options.map { it.label })
    }

    @Test fun unknownDecisionWordsAreDroppedAndEmptyFallsBackToAllowDeny() {
        val q = RelayPermissions.pending(guiState("allow", "rm_everything", "deny"))!!
        assertEquals(listOf("allow", "deny"), q.prompts.single().options.map { it.label })
        assertEquals(listOf("allow", "deny"), RelayPermissions.pending(guiState())!!.prompts.single().options.map { it.label })
    }

    @Test fun cliRequestsAreNotTreatedAsGuiAndStayAllowDeny() {
        val q = RelayPermissions.pending(state(Triple("r1", "Bash", 5)))!!
        assertTrue(!q.fromGui)
        assertEquals(listOf("Allow", "Deny"), q.prompts.single().options.map { it.label })
    }

    @Test fun waitingCountAndSessionsComeFromTheAgentState() {
        val s = guiState("allow", "deny", sessionId = "chat-9")
        assertEquals(2, RelayPermissions.pendingCount(s))
        assertEquals(listOf("chat-9"), RelayPermissions.waitingSessionIds(s))
        assertEquals(0, RelayPermissions.pendingCount(null))
    }

    @Test fun theOldestRequestIsAskedFirstAndNoneMeansNoCard() {
        assertEquals("old", RelayPermissions.pending(state(Triple("new", "Bash", 9), Triple("old", "Write", 2)))!!.id)
        assertNull(RelayPermissions.pending(state()))
        assertNull(RelayPermissions.pending(null))
    }

    // ---- 帧 -----------------------------------------------------------------------------------

    @Test fun framesMatchTheComputerSide() {
        assertEquals("""42["rpc-call",{"method":"s:abort"}]""", SocketFrames.event(null, "rpc-call", buildJsonObject { put("method", "s:abort") }))
        assertEquals("""4217["rpc-call",{"a":1}]""", SocketFrames.event(17, "rpc-call", buildJsonObject { put("a", 1) }))
        val event = SocketFrames.parse("""42["update",{"body":{"t":"new-message"}}]""") as SocketFrames.In.Event
        assertEquals("update", event.name)
        val ack = SocketFrames.parse("""439[{"ok":true}]""") as SocketFrames.In.Ack
        assertEquals(9L, ack.id)
        assertEquals(SocketFrames.In.Connected, SocketFrames.parse("""40{"sid":"x"}"""))
        assertEquals(SocketFrames.In.Rejected, SocketFrames.parse("""44{"message":"no"}"""))
        assertEquals(SocketFrames.In.Rejected, SocketFrames.parse("""44{"message":"Invalid authentication token"}"""))
        assertNull(SocketFrames.parse("garbage"))
        assertNull(SocketFrames.parse(""))
    }

    @Test fun websocketAddressFollowsTheServerScheme() {
        assertEquals("ws://h:1/v1/updates/?EIO=4&transport=websocket", RelayConnection.wsUrl("http://h:1/"))
        assertEquals("wss://h/v1/updates/?EIO=4&transport=websocket", RelayConnection.wsUrl("https://h"))
    }
}
