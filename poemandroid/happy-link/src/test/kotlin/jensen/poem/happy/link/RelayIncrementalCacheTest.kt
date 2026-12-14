package jensen.poem.happy.link

import jensen.poem.happy.crypto.AccountEncryption
import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RelayIncrementalCacheTest {
    private class Memory : RelayCache {
        val rows = mutableMapOf<String, JsonObject>()
        override suspend fun read(key: String) = rows[key]
        override suspend fun write(key: String, value: JsonObject) { rows[key] = value }
        override suspend fun remove(key: String) { rows.remove(key) }
    }
    private val account = RelayAccount("http://server", encodeBase64(ByteArray(32) { 7 }, Base64Variant.Url), "token")
    private val encryption = AccountEncryption.create(ByteArray(32) { 7 })
    private val cipher = encryption.dataKeyCipher(ByteArray(32) { 8 })
    private fun info() = RelaySession("mailbox", "chat", null, null, true, 0, false, cipher = cipher, agentState = null)
    private fun event(seq: Int) = buildJsonObject {
        put("seq", seq); put("id", "m$seq"); put("createdAt", seq * 1000)
        put("content", buildJsonObject {
            put("t", "encrypted")
            put("c", cipher.encryptToBase64(buildJsonObject { put("role", "user"); put("content", buildJsonObject { put("type", "text"); put("text", "message-$seq") }) }))
        })
    }
    private inner class Http : RelayHttp {
        val cursors = mutableListOf<Long>()
        override suspend fun get(server: String, path: String, token: String?): JsonObject {
            val after = path.substringAfter("after_seq=").substringBefore('&').toLong()
            cursors += after
            return buildJsonObject {
                put("sessionSeq", 2); put("hasMore", false)
                put("messages", JsonArray((1..2).filter { it > after }.map(::event)))
            }
        }
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = buildJsonObject { }
    }
    @Test fun restartRendersCacheThenRequestsOnlyNewSequences() = runTest {
        val cache = Memory(); val firstHttp = Http()
        val first = RelayChatSession(info(), account, firstHttp, RelayConnection(account, backgroundScope), backgroundScope, cache = cache)
        first.start(); runCurrent(); advanceTimeBy(400); runCurrent()
        assertEquals(listOf(0L), firstHttp.cursors)
        assertEquals(2, first.state.value.messages.size)
        first.stop(); runCurrent()

        val secondHttp = Http()
        val second = RelayChatSession(info(), account, secondHttp, RelayConnection(account, backgroundScope), backgroundScope, cache = cache)
        second.start(); runCurrent()
        assertEquals(listOf(2L), secondHttp.cursors)
        assertEquals(2, second.state.value.messages.size)
        second.stop()
    }
    @Test fun missingEncryptedChunkRecoversFromLastVerifiedPrefix() = runTest {
        val cache = Memory().apply { rows["relay-events:mailbox:"] = buildJsonObject { put("chunks", 1) } }
        val http = Http()
        val session = RelayChatSession(info(), account, http, RelayConnection(account, backgroundScope), backgroundScope, cache = cache)
        session.start(); runCurrent()
        assertEquals(listOf(0L), http.cursors)
        assertEquals(2, session.state.value.messages.size)
        session.stop()
    }
}
