package jensen.poem.happy.link

import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.RandomSource
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.PBEKeySpec

class RelayLoginTest {
    private val fastIterations = 100_000

    @Test fun pbkdf2MatchesJdkImplementation() {
        val salt = ByteArray(16) { (it * 3).toByte() }
        val ours = LoginCrypto.pbkdf2("pässword".toByteArray(), salt, 1000, 64)
        val spec = PBEKeySpec("pässword".toCharArray(), salt, 1000, 512)
        val jdk = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).encoded
        assertArrayEquals(jdk, ours)
    }

    @Test fun deriveSplitsIntoAuthAndWrapKeys() {
        val salt = ByteArray(16) { it.toByte() }
        val keys = LoginCrypto.derive("hunter2", salt, 1000)
        val dk = LoginCrypto.pbkdf2("hunter2".toByteArray(), salt, 1000, 64)
        assertArrayEquals(dk.copyOfRange(0, 32), keys.authKey)
        assertArrayEquals(dk.copyOfRange(32, 64), keys.wrapKey)
        assertFalse(keys.authKey.contentEquals(keys.wrapKey))
    }

    @Test fun wrapUnwrapRoundTrip() {
        val secret = ByteArray(32) { (it + 1).toByte() }
        val key = ByteArray(32) { (it * 7).toByte() }
        val wrapped = LoginCrypto.wrap(secret, key)
        assertEquals(12 + 32 + 16, decodeBase64(wrapped).size)
        assertArrayEquals(secret, LoginCrypto.unwrap(wrapped, key))
    }

    @Test fun wrongKeyOrTamperedDataDoesNotUnwrap() {
        val secret = ByteArray(32) { 9 }
        val key = ByteArray(32) { 1 }
        val wrapped = LoginCrypto.wrap(secret, key)
        assertNull(LoginCrypto.unwrap(wrapped, ByteArray(32) { 2 }))
        val bytes = decodeBase64(wrapped)
        bytes[20] = (bytes[20].toInt() xor 1).toByte()
        assertNull(LoginCrypto.unwrap(encodeBase64(bytes), key))
        assertNull(LoginCrypto.unwrap("not base64 !!", key))
    }

    /** 记住注册内容、按协议应答的假服务器。 */
    private class FakeAccountServer : RelayHttp {
        var stored: JsonObject? = null
        var taken = false
        override suspend fun get(server: String, path: String, token: String?) = JsonObject(emptyMap())
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = JsonObject(emptyMap())
        override suspend fun postAnonymous(server: String, path: String, body: JsonObject): JsonObject = when (path) {
            "/v1/login/register" -> {
                if (taken) throw RelayException("username taken", 409)
                stored = body
                buildJsonObject { put("token", "tok-reg"); put("username", "alice") }
            }
            "/v1/login/salt" -> {
                val s = stored
                buildJsonObject {
                    put("salt", (s?.get("salt") as? JsonPrimitive)?.content ?: encodeBase64(ByteArray(16)))
                    put("iterations", 100_000)
                }
            }
            "/v1/login/login" -> {
                val s = stored
                if (s == null || s["authKey"] != body["authKey"]) throw RelayException("invalid credentials", 401)
                buildJsonObject {
                    put("token", "tok-login"); put("username", "alice")
                    put("publicKey", (s["publicKey"] as JsonPrimitive).content)
                    put("wrappedSecret", (s["wrappedSecret"] as JsonPrimitive).content)
                    put("salt", (s["salt"] as JsonPrimitive).content)
                    put("iterations", 100_000)
                }
            }
            else -> error(path)
        }
    }

    private val counter = RandomSource { n -> ByteArray(n) { (it + 5).toByte() } }

    @Test fun registerThenLoginYieldsSameMasterSecret() = runTest {
        val server = FakeAccountServer()
        val login = RelayLogin(server, counter, fastIterations)
        val registered = login.register("http://s/", "alice", "correct horse")
        assertEquals("http://s", registered.server)
        assertEquals("tok-reg", registered.token)
        val body = server.stored!!
        assertEquals(setOf("username", "salt", "iterations", "authKey", "wrappedSecret", "publicKey", "challenge", "signature"), body.keys)
        assertEquals(32, decodeBase64((body["authKey"] as JsonPrimitive).content).size)

        val again = login.login("http://s", "alice", "correct horse")
        assertEquals("tok-login", again.token)
        assertEquals(registered.secret, again.secret)
        assertEquals(32, decodeBase64(again.secret, Base64Variant.Url).size)
    }

    @Test fun wrongPasswordIsAClearError() = runTest {
        val server = FakeAccountServer()
        val login = RelayLogin(server, counter, fastIterations)
        login.register("http://s", "alice", "right-password")
        try {
            login.login("http://s", "alice", "wrong-password")
            fail()
        } catch (e: RelayException) {
            assertEquals(401, e.status)
            assertTrue(e.message!!.contains("password", ignoreCase = true))
        }
    }

    @Test fun takenUsernameAndBadInputAreRejected() = runTest {
        val server = FakeAccountServer().apply { taken = true }
        val login = RelayLogin(server, counter, fastIterations)
        try { login.register("http://s", "alice", "pw"); fail() } catch (e: RelayException) { assertEquals(409, e.status) }
        try { login.register("http://s", "a!", "pw"); fail() } catch (_: RelayException) {}
        try { login.login("s.example.com", "alice", "pw"); fail() } catch (_: RelayException) {}
        try { login.login("http://s", "alice", ""); fail() } catch (_: RelayException) {}
    }
}
