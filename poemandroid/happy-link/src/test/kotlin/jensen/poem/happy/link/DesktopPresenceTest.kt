package jensen.poem.happy.link

import jensen.poem.happy.crypto.AccountEncryption
import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException

@OptIn(ExperimentalCoroutinesApi::class)
class DesktopPresenceTest {
    private val secret = ByteArray(32) { 7 }
    private val encryption = AccountEncryption.create(secret)
    private val key = ByteArray(32) { 8 }
    private fun account(server: String = "http://server") = RelayAccount(server, encodeBase64(secret, Base64Variant.Url), "token")
    private fun snapshot(active: Boolean) = buildJsonObject {
        put("sessions", buildJsonArray { add(buildJsonObject {
            put("id", "desktop"); put("active", active); put("updatedAt", 1)
            put("dataEncryptionKey", encodeBase64(encryption.encryptDataEncryptionKey(key)))
            put("metadata", encryption.dataKeyCipher(key).encryptToBase64(buildJsonObject { put("desktop", true); put("name", "Poem") }))
        }) })
    }
    private class Http(var answer: JsonObject, var offline: Boolean = false) : RelayHttp {
        var checks = 0
        var writes = 0
        val secondCheck = CompletableDeferred<Unit>()
        override suspend fun get(server: String, path: String, token: String?): JsonObject {
            check(path == "/v1/sessions") { "Unexpected request: $path" }
            checks++
            if (checks == 2) secondCheck.complete(Unit)
            if (offline) throw IOException("offline")
            return answer
        }
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject {
            if (path == "/v1/sessions/sync") return get(server, "/v1/sessions", token)
            writes++
            error("Offline operation must not send a message")
        }
    }
    private class Cache(private var sessions: JsonObject) : RelayCache {
        override suspend fun read(key: String) = if (key == "sessions") sessions else null
        override suspend fun write(key: String, value: JsonObject) { if (key == "sessions") sessions = value }
        override suspend fun remove(key: String) { }
    }

    @Test fun offlineRequestsShareOneCheckAndNeverSendMessages() = runTest {
        val http = Http(snapshot(false))
        val client = RelayClient(account(), http, RelayConnection(account(), backgroundScope), backgroundScope,
            presenceClock = { testScheduler.currentTime })
        try {
            (1..10).map { async { try { client.desktop("settings.get"); fail("must fail") } catch (e: RelayException) { assertEquals("desktop_offline", e.code) } } }.awaitAll()
            val chat = client.chat("saved-chat")
            chat.start(); runCurrent()
            assertEquals(ComputerLink.Offline, chat.link.value)
            try {
                chat.sendReliable("do not queue this offline", Mode("poem", "poem", "medium", null, "default"), emptyList(), "one")
                fail("must not accept offline delivery")
            } catch (e: RelayException) { assertEquals("desktop_offline", e.code) }
            assertEquals(1, http.checks)
            assertEquals(0, http.writes)
            assertTrue(chat.state.value.messages.isEmpty())
        } finally { client.close() }
    }

    @Test fun cachedActiveSessionCannotProveThatComputerIsOnline() = runTest {
        val http = Http(snapshot(true), offline = true)
        val client = RelayClient(account(), http, RelayConnection(account(), backgroundScope), backgroundScope, Cache(snapshot(true)),
            presenceClock = { testScheduler.currentTime })
        try {
            assertTrue(client.cachedSessions().single().active)
            try { client.desktop("settings.get"); fail("stale cache must not be online") }
            catch (e: RelayException) { assertEquals("desktop_offline", e.code) }
            assertEquals(ComputerLink.Offline, client.desktopLink.value)
            assertEquals(1, http.checks)
            assertEquals(0, http.writes)
        } finally { client.close() }
    }

    @Test fun offlineChecksBackOffButManualRefreshBypassesCooldown() = runTest {
        var now = 0L
        val http = Http(snapshot(false))
        val client = RelayClient(account(), http, RelayConnection(account(), backgroundScope), backgroundScope, presenceClock = { now })
        try {
            client.sessions(); now = 4_999; client.sessions(); assertEquals(1, http.checks)
            now = 5_000; client.sessions(); now = 14_999; client.sessions(); assertEquals(2, http.checks)
            now = 15_000; client.sessions(); now = 34_999; client.sessions(); assertEquals(3, http.checks)
            client.sessions(force = true); assertEquals(4, http.checks)
            client.sessions(force = true); assertEquals(4, http.checks)
        } finally { client.close() }
    }

    @Test fun realtimeHeartbeatChangesAvailabilityWithoutAnotherHttpProbe() = runBlocking {
        val server = MockWebServer()
        val ready = CompletableDeferred<WebSocket>()
        server.enqueue(MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) { webSocket.send("0{}") }
            override fun onMessage(webSocket: WebSocket, text: String) {
                if (text.startsWith("40")) { webSocket.send("40{}"); ready.complete(webSocket) }
            }
        }))
        server.start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val account = account(server.url("/").toString().trimEnd('/'))
        val http = Http(snapshot(false))
        val connection = RelayConnection(account, scope)
        val client = RelayClient(account, http, connection, scope)
        try {
            client.sessions()
            connection.start()
            val socket = withTimeout(5_000) { ready.await() }
            withTimeout(5_000) { connection.connected.first { it } }
            // Allow the reconnect snapshot to finish before measuring event-only recovery.
            withTimeout(5_000) { http.secondCheck.await() }
            client.sessions()
            val checks = http.checks
            socket.send("42[\"ephemeral\",{\"type\":\"activity\",\"id\":\"desktop\",\"active\":true}]")
            withTimeout(5_000) { client.desktopLink.first { it == ComputerLink.Online } }
            assertEquals(checks, http.checks)
            socket.send("42[\"ephemeral\",{\"type\":\"activity\",\"id\":\"desktop\",\"active\":false}]")
            withTimeout(5_000) { client.desktopLink.first { it == ComputerLink.Offline } }
            try { client.desktop("settings.get"); fail("offline push must block RPC") }
            catch (e: RelayException) { assertEquals("desktop_offline", e.code) }
            assertEquals(checks, http.checks)
        } finally { client.close(); scope.cancel(); server.shutdown() }
    }
}
