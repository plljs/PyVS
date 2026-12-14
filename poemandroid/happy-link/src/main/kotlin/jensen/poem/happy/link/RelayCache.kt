package jensen.poem.happy.link

import kotlinx.serialization.json.JsonObject

/** Implementations must encrypt/authenticate data and isolate server + account + key. */
interface RelayCache {
    suspend fun read(key: String): JsonObject?
    suspend fun write(key: String, value: JsonObject)
    suspend fun remove(key: String)
}

internal suspend fun RelayCache.readSafe(key: String): JsonObject? = try { read(key) }
catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { null }
internal suspend fun RelayCache.removeSafe(key: String) {
    try { remove(key) } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { }
}
internal suspend fun RelayCache.writeSafe(key: String, value: JsonObject) {
    try { write(key, value) } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { }
}

/** Cache only safe profile reads. Authentication failures always reach the account owner. */
class CachedRelayHttp(private val delegate: RelayHttp, private val cache: RelayCache) : RelayHttp by delegate {
    override suspend fun send(method: String, server: String, path: String, token: String?, body: JsonObject?): JsonObject {
        if (method != "GET" || path != "/v1/account/me") {
            val result = delegate.send(method, server, path, token, body)
            if (method == "PUT" && path == "/v1/account/me") cache.removeSafe("profile")
            return result
        }
        val old = cache.readSafe("profile")
        val revision = old?.get("revision") as? kotlinx.serialization.json.JsonPrimitive
        val query = revision?.content?.takeIf { it.matches(Regex("[a-f0-9]{64}")) }?.let { "?known=$it" }.orEmpty()
        val answer = try { delegate.send(method, server, path + query, token, body) }
        catch (e: kotlinx.coroutines.CancellationException) { throw e }
        catch (e: Exception) {
            if (old != null && (e !is RelayException || e.status == null)) return old
            throw e
        }
        if ((answer["notModified"] as? kotlinx.serialization.json.JsonPrimitive)?.content == "true") return old ?: delegate.send(method, server, path, token, body)
        cache.writeSafe("profile", answer)
        return answer
    }
}
