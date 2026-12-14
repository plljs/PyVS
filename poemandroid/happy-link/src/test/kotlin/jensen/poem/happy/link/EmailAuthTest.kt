package jensen.poem.happy.link

import jensen.poem.happy.crypto.Sodium
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.decryptBox
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.*
import org.junit.Test

class EmailAuthTest {
    @Test fun httpPreservesServerResendDelayForPublicAndAuthenticatedEmail() = runTest {
        val server = okhttp3.mockwebserver.MockWebServer()
        server.start()
        try {
            val http = OkRelayHttp()
            for (authenticated in listOf(false, true)) {
                server.enqueue(okhttp3.mockwebserver.MockResponse().setResponseCode(429)
                    .setBody("""{"error":"Wait before retrying","code":"email_rate_limited","retryAfter":120}"""))
                try {
                    if (authenticated) http.send("POST", server.url("/").toString(), "/v1/account/email/code", "token", buildJsonObject {})
                    else http.postAnonymous(server.url("/").toString(), "/v1/login/email/code", buildJsonObject {})
                    fail("Expected rate limit")
                } catch (e: RelayException) {
                    assertEquals(429, e.status)
                    assertEquals("email_rate_limited", e.code)
                    assertEquals(120, e.retryAfter)
                }
            }
        } finally { server.shutdown() }
    }

    private val proof = EmailProof("a".repeat(48), "123456")
    private class MailServer : RelayHttp {
        val keys = Sodium.boxKeypair()
        val calls = mutableListOf<Pair<String, JsonObject?>>()
        override suspend fun get(server: String, path: String, token: String?) = send("GET", server, path, token, null)
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = send("POST", server, path, token, body)
        override suspend fun send(method: String, server: String, path: String, token: String?, body: JsonObject?): JsonObject {
            calls += path to body
            return when (path) {
                "/v1/login/email/key" -> buildJsonObject { put("publicKey", encodeBase64(keys.publicKey)) }
                "/v1/login/email/code", "/v1/account/email/code" -> buildJsonObject { put("challengeId", "a".repeat(48)) }
                else -> buildJsonObject {}
            }
        }
    }

    @Test fun newPasswordPolicyMatchesRecoveryAndDoesNotAllowWhitespace() {
        listOf("NewPassword1", "a".repeat(63) + "1", "中文Password1").forEach { assertTrue(it, validNewAccountPassword(it)) }
        listOf("short1", "abcdefgh", "12345678", "abc def1", "abcdefg1\u00a0", "abcdefg1\uFEFF", "a".repeat(64) + "1").forEach { assertFalse(it, validNewAccountPassword(it)) }
        assertTrue(validAccountEmail(" Alice+poem@EXAMPLE.com "))
        listOf("alice", "a@", "a @example.com", "a@local", "x".repeat(65) + "@example.com").forEach { assertFalse(validAccountEmail(it)) }
    }

    @Test fun passwordResetUsesPublicKeyEncryptionAndBindsTheEmailProof() = runTest {
        val server = MailServer()
        RelayLogin(server).resetPassword("https://example.com", " alice@example.com ", "NewPassword1", proof)
        val request = server.calls.last()
        assertEquals("/v1/login/email/reset-password", request.first)
        val body = request.second!!
        assertEquals(JsonPrimitive("alice@example.com"), body["email"])
        assertEquals(JsonPrimitive(proof.challengeId), body["emailChallengeId"])
        assertEquals(JsonPrimitive(proof.code), body["emailCode"])
        assertFalse(body.containsKey("password"))
        assertFalse(body.toString().contains("NewPassword1"))
        val encrypted = decodeBase64((body["encryptedPassword"] as JsonPrimitive).content)
        assertEquals("NewPassword1", decryptBox(encrypted, server.keys.secretKey)!!.toString(Charsets.UTF_8))
    }

    @Test fun invalidResetAndEmailStopBeforeAnyRequest() = runTest {
        val server = MailServer()
        val login = RelayLogin(server)
        try { login.resetPassword("https://example.com", "alice@example.com", "password", proof); fail() }
        catch (e: RelayException) { assertEquals("password_invalid", e.code) }
        try { login.requestEmailCode("https://example.com", "invalid", "register"); fail() }
        catch (e: RelayException) { assertEquals("email_invalid", e.code) }
        assertTrue(server.calls.isEmpty())
    }

    @Test fun emailProofAndPurposeAreIncludedInAuthenticatedSecurityOperations() = runTest {
        val server = MailServer()
        val api = AccountApi(server, RelayAccount("https://example.com", "secret", "token"))
        api.requestEmailCode("change-password")
        assertEquals(JsonPrimitive("change-password"), server.calls.last().second!!["purpose"])
        api.enableTwoFactor("654321", proof)
        api.disableTwoFactor("654321", proof)
        for ((path, body) in server.calls.takeLast(2)) {
            assertTrue(path.endsWith("/enable") || path.endsWith("/disable"))
            assertEquals(JsonPrimitive("123456"), body!!["emailCode"])
            assertEquals(JsonPrimitive(proof.challengeId), body["emailChallengeId"])
            assertEquals(JsonPrimitive("654321"), body["code"])
        }
    }

    @Test fun configuredExpirationAndUnlimitedResendsAreKept() {
        for (minutes in listOf(1, 5, 60)) {
            val reply = emailChallenge(buildJsonObject {
                put("challengeId", proof.challengeId); put("expiresIn", minutes * 60); put("retryAfter", 0)
            })
            assertEquals(proof.challengeId, reply.challengeId)
            assertEquals(minutes * 60, reply.expiresIn)
            assertEquals(0, reply.retryAfter)
        }
        val legacy = emailChallenge(buildJsonObject { put("challengeId", proof.challengeId) })
        assertEquals(600, legacy.expiresIn)
        assertEquals(60, legacy.retryAfter)
    }

    @Test fun malformedChallengeTimingIsRejected() {
        for (expiry in listOf(0, -1, 3601)) {
            try {
                emailChallenge(buildJsonObject { put("challengeId", proof.challengeId); put("expiresIn", expiry) })
                fail("Invalid expiry must be rejected")
            } catch (_: RelayException) { }
        }
    }
}
