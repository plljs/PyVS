package jensen.poem.happy.link

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class RelayCacheTest {
    private class Memory : RelayCache {
        val rows = mutableMapOf<String, JsonObject>()
        override suspend fun read(key: String) = rows[key]
        override suspend fun write(key: String, value: JsonObject) { rows[key] = value }
        override suspend fun remove(key: String) { rows.remove(key) }
    }
    private class Http : RelayHttp {
        val paths = mutableListOf<String>()
        var answer = buildJsonObject { put("username", "alice"); put("avatar", "private-avatar"); put("revision", "a".repeat(64)) }
        var failure: Exception? = null
        override suspend fun get(server: String, path: String, token: String?): JsonObject {
            paths += path
            failure?.let { throw it }
            return answer
        }
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = answer
    }
    @Test fun unchangedProfileUsesFingerprintAndRetainsAvatar() = runTest {
        val http = Http(); val memory = Memory(); val cached = CachedRelayHttp(http, memory)
        val first = cached.send("GET", "http://server", "/v1/account/me", "token", null)
        http.answer = buildJsonObject { put("notModified", true); put("revision", "a".repeat(64)) }
        assertEquals(first, cached.send("GET", "http://server", "/v1/account/me", "token", null))
        assertEquals("/v1/account/me?known=" + "a".repeat(64), http.paths.last())
    }
    @Test fun offlineCanReadButRevocationAndCancellationAlwaysPropagate() = runTest {
        val http = Http(); val cached = CachedRelayHttp(http, Memory())
        val first = cached.send("GET", "http://server", "/v1/account/me", "token", null)
        http.failure = java.io.IOException("offline")
        assertEquals(first, cached.send("GET", "http://server", "/v1/account/me", "token", null))
        for (failure in listOf(RelayException("revoked", 401), RelayException("forbidden", 403), CancellationException("closed"))) {
            http.failure = failure
            try { cached.send("GET", "http://server", "/v1/account/me", "token", null); fail("must propagate") }
            catch (e: Exception) { assertSame(failure, e) }
        }
    }
    @Test fun cacheDiskFailureDoesNotBreakAuthenticatedRequests() = runTest {
        val broken = object : RelayCache {
            override suspend fun read(key: String): JsonObject? = throw java.io.IOException("disk")
            override suspend fun write(key: String, value: JsonObject) { throw java.io.IOException("disk") }
            override suspend fun remove(key: String) = Unit
        }
        val http = Http()
        assertEquals(http.answer, CachedRelayHttp(http, broken).send("GET", "http://server", "/v1/account/me", "token", null))
    }
}
