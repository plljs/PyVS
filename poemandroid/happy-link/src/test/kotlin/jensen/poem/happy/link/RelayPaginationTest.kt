package jensen.poem.happy.link

import jensen.poem.happy.crypto.AccountEncryption
import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RelayPaginationTest {
    private val account = RelayAccount("http://server", encodeBase64(ByteArray(32) { 7 }, Base64Variant.Url), "token")
    private val cipher = AccountEncryption.create(ByteArray(32) { 7 }).dataKeyCipher(ByteArray(32) { 8 })
    private fun info() = RelaySession("mailbox", "chat", null, null, true, 0, false, desktop = true, cipher = cipher, agentState = null)
    private fun message(id: String, time: Long) = Message(id, "user", time, listOf(Block.Text(id)))
    private class Http : RelayHttp {
        val cursors = mutableListOf<Long>()
        override suspend fun get(server: String, path: String, token: String?): JsonObject {
            cursors += path.substringAfter("after_seq=").substringBefore('&').toLong()
            return buildJsonObject { put("sessionSeq",100); put("hasMore",false); put("messages",JsonArray(emptyList())) }
        }
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = buildJsonObject {}
    }

    @Test fun opensOnlyRecentPageAndFetchesOlderOnlyOnDemand() = runTest {
        val http = Http()
        var latestCalls = 0
        val olderCalls = mutableListOf<String>()
        val session = RelayChatSession(info(), account, http, RelayConnection(account,backgroundScope), backgroundScope,
            target = "desktop-chat", history = {
                latestCalls++
                DesktopHistorySnapshot(listOf(message("m30",30)),true,100,false,true,"m30",true)
            }, olderHistory = { before ->
                olderCalls += before
                DesktopHistorySnapshot(listOf(message("m1",1)),true,100,false,false,null,true)
            })
        session.start(); runCurrent()
        assertEquals(1,latestCalls)
        assertTrue(olderCalls.isEmpty())
        assertEquals(listOf("m30"),session.state.value.messages.map { it.id })
        assertTrue(session.state.value.hasMore)
        // Do not replay the full mailbox after opening a canonical history page.
        assertEquals(listOf(100L),http.cursors)
        session.loadOlder()
        assertEquals(listOf("m30"),olderCalls)
        assertEquals(listOf("m1","m30"),session.state.value.messages.map { it.id })
        assertFalse(session.state.value.hasMore)
        session.loadOlder()
        assertEquals(1,olderCalls.size)
        session.stop()
    }

    @Test fun duplicateLoadOlderIsDeduplicatedAndFailureCanBeRetried() = runTest {
        val gate = CompletableDeferred<Unit>()
        var calls = 0
        val session = RelayChatSession(info(),account,Http(),RelayConnection(account,backgroundScope),backgroundScope,
            target="chat",history={ DesktopHistorySnapshot(listOf(message("recent",30)),true,100,false,true,"recent",true) },
            olderHistory={
                calls++; gate.await()
                if (calls == 1) throw RelayException("offline")
                DesktopHistorySnapshot(listOf(message("older",1)),true,100,false,false,null,true)
            })
        session.start(); runCurrent()
        val first = launch { session.loadOlder() }; runCurrent()
        assertTrue(session.state.value.loadingOlder)
        session.loadOlder()
        assertEquals(1,calls)
        gate.complete(Unit); first.join()
        assertFalse(session.state.value.loadingOlder)
        assertTrue(session.state.value.hasMore)
        assertNotNull(session.state.value.failure)
        session.loadOlder()
        assertEquals(2,calls)
        assertEquals(2,session.state.value.messages.size)
        session.stop()
    }

    @Test fun partialPagesNeverDeleteUnrequestedMessages() {
        val reducer = ComputerChatReducer()
        reducer.desktopPage(listOf(message("a",1), message("b",2)),true,false)
        reducer.desktopPage(listOf(message("b",2), message("c",3)),true,false)
        assertEquals(listOf("a","b","c"),reducer.state.messages.map { it.id })
        assertTrue(reducer.state.hasMore)
    }
}
