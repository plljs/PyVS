package jensen.poem.happy.link

import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.RandomSource
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.decodeHex
import jensen.poem.happy.crypto.encodeBase64
import jensen.poem.happy.crypto.encodeHex
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class ModelSyncTest {
    private val master = ByteArray(32) { it.toByte() }
    private val iv = RandomSource { n -> ByteArray(n) { it.toByte() } }
    private val payload = SyncPayload(
        updatedAt = 1730000000000, device = "LAPTOP", activeProfileId = "p1",
        profiles = listOf(SyncProfile("p1", "OpenAI", "openai-compat", "https://api.example.com/v1", "sk-fake-123", "gpt-4o", listOf("gpt-4o", "gpt-4o-mini"))),
    )

    // 期望值由独立实现(Node crypto 的 HMAC-SHA512 树 / AES-256-GCM)算出
    private val expectedKeyHex = "f50a1bdb773733ff791cd9700396f5a5446b3e44867ffe616a52cdc5e5804745"
    private val nodeCipher = "AAECAwQFBgcICQoLM81siFt48j2w79fUMdOcToDYjgb1M1gDzAhXjcxLKJQcjhvK05G27MHTjaW2AjIv4taWFnlks1q4T/sXvhyN/deH9HnH/RE0B6FbF8dZB/6nY8WR8n6m//giik2p4nzjtaGYF34QnRxTJ3QLJXsFKK/mnxiaWv9sJpe29tBlC0mI2dPVpL6VBrDrTJgonUQVVuJSXFB0KN7UYaK2uAJzXpDzhhSyMYPmvM/5PL4wyNEu61taM5mOuXDK09nGcnIp2o+LB/2BPV4KUGbOEyQapZ5/XYpOcFb4+2U38QGMB/0cpebmPJGTkWGnX9yzvloPMUU+wiNrk8gzFsjW8QGhMpnDqJg1RsnDim8M"

    @Test fun syncKeyFixedVector() {
        assertEquals(expectedKeyHex, encodeHex(ModelSync.syncKey(master)).lowercase())
    }

    @Test fun decryptsOtherImplementationsOutput() {
        assertEquals(payload, ModelSync.decryptPayload(nodeCipher, decodeHex(expectedKeyHex)))
    }

    @Test fun roundTripAndLayout() {
        val key = ModelSync.syncKey(master)
        val sealed = ModelSync.encryptPayload(payload, key, iv)
        val raw = decodeBase64(sealed)
        assertArrayEquals(ByteArray(12) { it.toByte() }, raw.copyOfRange(0, 12))
        assertEquals(payload, ModelSync.decryptPayload(sealed, key))
    }

    /** 电脑端(Rust crypto::encrypt)写入的格式:最前面多一个 0x00 版本字节。手机必须能解 */
    @Test fun decryptsTheDesktopFormatWithAVersionByte() {
        val key = ModelSync.syncKey(master)
        val noVersion = decodeBase64(ModelSync.encryptPayload(payload, key, iv))
        val desktop = encodeBase64(byteArrayOf(0) + noVersion)
        assertEquals(payload, ModelSync.decryptPayload(desktop, key))
        // 版本字节之后被改动一位,仍然解不开
        val tampered = byteArrayOf(0) + noVersion
        tampered[tampered.size - 1] = (tampered[tampered.size - 1].toInt() xor 1).toByte()
        assertNull(ModelSync.decryptPayload(encodeBase64(tampered), key))
    }

    @Test fun tamperedOrWrongKeyFails() {
        val key = ModelSync.syncKey(master)
        val raw = decodeBase64(ModelSync.encryptPayload(payload, key, iv))
        raw[raw.size - 1] = (raw[raw.size - 1].toInt() xor 1).toByte()
        assertNull(ModelSync.decryptPayload(encodeBase64(raw), key))
        assertNull(ModelSync.decryptPayload(ModelSync.encryptPayload(payload, key, iv), ModelSync.syncKey(ByteArray(32) { 9 })))
        assertNull(ModelSync.decryptPayload("not base64 !!", key))
        assertNull(ModelSync.decryptPayload("AAAA", key))
    }

    @Test fun parsesProtocolJsonIgnoringUnknownFields() {
        val key = ModelSync.syncKey(master)
        val text = """{"v":1,"updatedAt":5,"device":"d","activeProfileId":null,"extra":1,"profiles":[{"id":"a","name":"A","kind":"gemini","baseUrl":"u","apiKey":"k","model":"m","models":["m"],"x":2}]}"""
        val sealed = encodeBase64(jensen.poem.happy.crypto.Aes256Gcm.encrypt(text.encodeToByteArray(), key, iv))
        val got = ModelSync.decryptPayload(sealed, key)!!
        assertEquals("gemini", got.profiles.single().kind)
        assertNull(got.activeProfileId)
    }

    @Test fun extraFieldsRoundTripUnchanged() {
        val key = ModelSync.syncKey(master)
        val text = """{"v":1,"profiles":[{"id":"a","extra":{"max_tokens":4096,"temperature":0.2,"model_settings":{"x":[1,2]},"unknown":"keep"}}]}"""
        val sealed = encodeBase64(jensen.poem.happy.crypto.Aes256Gcm.encrypt(text.encodeToByteArray(), key, iv))
        val got = ModelSync.decryptPayload(sealed, key)!!
        val again = ModelSync.decryptPayload(ModelSync.encryptPayload(got, key, iv), key)!!
        assertEquals(got.profiles.single().extra, again.profiles.single().extra)
        assertEquals("keep", (got.profiles.single().extra!!["unknown"] as kotlinx.serialization.json.JsonPrimitive).content)
    }

    @Test fun metaModelAddsOverridesOnlyWhenPhoneChangedTheProfile() {
        val p = payload.profiles.single()
        assertEquals(setOf("profileId", "model"), ModelSync.metaModel(p, "gpt-4o", p).keys)
        assertEquals(setOf("profileId", "model", "baseUrl", "apiKey", "kind"), ModelSync.metaModel(p.copy(baseUrl = "https://mine/v1"), "gpt-4o", p).keys)
        assertEquals(setOf("profileId", "model", "baseUrl", "apiKey", "kind"), ModelSync.metaModel(p, "x", null).keys)
    }

    @Test fun implausibleKeyIsNeverPutInMetaAndIsReported() {
        val p = payload.profiles.single()
        val bad = p.copy(baseUrl = "https://mine/v1", apiKey = "sk-中文 key")
        val meta = ModelSync.metaModel(bad, "gpt-4o", p)
        assertFalse(meta.containsKey("apiKey"))
        assertEquals("API key for p1 is not plausible; not sent", ModelSync.metaModelKeyProblem(bad))
        assertNull(ModelSync.metaModelKeyProblem(p))
    }

    private class Http(val answer: () -> JsonObject) : RelayHttp {
        override suspend fun get(server: String, path: String, token: String?): JsonObject { assertEquals("/v1/kv/sync:models:v1", path); return answer() }
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = JsonObject(emptyMap())
    }

    private val account = RelayAccount("http://x", encodeBase64(ByteArray(32) { it.toByte() }, Base64Variant.Url), "tok")

    @Test fun fetchStates() = runTest {
        val key = ModelSync.syncKey(master)
        val ok = Http { buildJsonObject { put("key", "k"); put("value", ModelSync.encryptPayload(payload, key, iv)); put("version", 0) } }
        assertEquals(ModelSyncResult.Synced(payload), ModelSync.fetch(ok, account))
        assertEquals(ModelSyncResult.NotSynced, ModelSync.fetch(Http { throw RelayException("x", 404) }, account))
        val other = Http { buildJsonObject { put("value", ModelSync.encryptPayload(payload, ByteArray(32) { 1 }, iv)) } }
        assertEquals(ModelSyncResult.KeyMismatch, ModelSync.fetch(other, account))
        try { ModelSync.fetch(Http { throw RelayException("x", 401) }, account); fail() } catch (e: RelayException) { assertTrue(e.isTokenRejected) }
    }
}
