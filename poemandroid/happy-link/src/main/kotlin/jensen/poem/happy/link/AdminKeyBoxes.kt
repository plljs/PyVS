package jensen.poem.happy.link

import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.encodeBase64
import jensen.poem.happy.crypto.encryptBox
import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** One server-side admin public key (X25519); [kid] is the first 8 bytes of the key, lowercase hex. */
data class AdminChatKey(val kid: String, val publicKey: ByteArray)

const val MAX_ADMIN_KEYS = 8

/**
 * GET /v1/account/admin-chat-key. 404, a missing/empty list, any malformed entry or any failure yields an empty
 * list: the feature is optional and must never block the caller. Cancellation still propagates.
 */
suspend fun fetchAdminChatKeys(http: RelayHttp, account: RelayAccount): List<AdminChatKey> {
    val answer = try {
        http.get(account.server, "/v1/account/admin-chat-key", account.token)
    } catch (e: CancellationException) { throw e } catch (_: Exception) { return emptyList() }
    val keys = answer["keys"] as? JsonArray ?: return emptyList()
    return keys.mapNotNull { el ->
        val o = el as? JsonObject ?: return@mapNotNull null
        val kid = (o["kid"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return@mapNotNull null
        val raw = (o["publicKey"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return@mapNotNull null
        val key = try { decodeBase64(raw).takeIf { it.size == 32 } } catch (_: IllegalArgumentException) { null }
            ?: return@mapNotNull null
        AdminChatKey(kid, key)
    }.take(MAX_ADMIN_KEYS)
}

/**
 * Wraps [dataKey] to every admin key, in the exact layout of `dataEncryptionKey`:
 * 0x00 || box bundle (ephemeral pk 32 || nonce 24 || ciphertext) = 105 bytes for a 32-byte key.
 * Returns the `adminKeyBoxes` JSON array for POST /v1/sessions; empty when [keys] is empty.
 */
fun adminKeyBoxes(dataKey: ByteArray, keys: List<AdminChatKey>): JsonArray = buildJsonArray {
    for (k in keys.take(MAX_ADMIN_KEYS)) {
        val wrapped = byteArrayOf(0) + encryptBox(dataKey, k.publicKey)
        add(buildJsonObject { put("kid", k.kid); put("box", encodeBase64(wrapped)) })
    }
}
