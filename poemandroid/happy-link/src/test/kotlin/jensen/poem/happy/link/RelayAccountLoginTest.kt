package jensen.poem.happy.link

import jensen.poem.happy.crypto.RandomSource
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class RelayAccountLoginTest {
    @Test fun emailRegistrationAndPasswordChangePreserveTheOriginalDataKey() = runTest {
        val server = FakeServer()
        val login = RelayLogin(server, counter, fast)
        val registerProof = EmailProof("a".repeat(48), "123456")
        val registered = login.register("http://s", "alice", "OldPassword1", CaptchaAnswer("c", "x"), device,
            "alice@example.com", registerProof)
        val registration = server.calls.single { it.path == "/v1/login/register" }.body!!
        assertEquals(JsonPrimitive("alice@example.com"), registration["email"])
        assertEquals(JsonPrimitive(registerProof.challengeId), registration["emailChallengeId"])
        assertEquals(JsonPrimitive("123456"), registration["emailCode"])
        val changeProof = EmailProof("b".repeat(48), "654321")
        val updated = AccountApi(server, registered, counter, fast).changePassword("alice", "OldPassword1", "NewPassword2", changeProof)
        val change = server.calls.single { it.path == "/v1/login/password" }.body!!
        assertEquals(JsonPrimitive(changeProof.challengeId), change["emailChallengeId"])
        assertEquals(JsonPrimitive("654321"), change["emailCode"])
        assertEquals(registered.secret, updated.secret)
        assertEquals(registered.secret, login.login("http://s", "alice", "NewPassword2", CaptchaAnswer("c", "x"), device).secret)
        assertFalse(change.toString().contains("NewPassword2"))
    }
    @Test fun disableTwoFactorSendsAuthenticatedCode() = runTest {
        val server = FakeServer()
        val api = AccountApi(server, RelayAccount("http://s", "secret", "tok"))
        api.disableTwoFactor(" 123456 ")
        val call = server.calls.single()
        assertEquals("POST", call.method)
        assertEquals("/v1/account/2fa/disable", call.path)
        assertEquals("tok", call.token)
        assertEquals(JsonPrimitive("123456"), call.body!!["code"])
    }
    private val fast = 100_000
    private val counter = RandomSource { n -> ByteArray(n) { (it + 5).toByte() } }
    private val device = DeviceInfo("dev_ABCDEFGH12345678", "Pixel 9", "android")

    private class Call(val method: String, val path: String, val token: String?, val body: JsonObject?)

    /** 按协议应答的假服务器,记录每次请求。 */
    private class FakeServer : RelayHttp {
        val calls = mutableListOf<Call>()
        var stored: JsonObject? = null
        var totp = false
        var captchaOk = true
        var tokenValid = true
        var devices = mutableListOf<JsonObject>()

        override suspend fun get(server: String, path: String, token: String?) = send("GET", server, path, token, null)
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = send("POST", server, path, token, body)
        override suspend fun postAnonymous(server: String, path: String, body: JsonObject) = send("POST", server, path, null, body)

        private fun session(s: JsonObject, token: String) = buildJsonObject {
            put("token", token); put("username", "alice")
            put("publicKey", (s["publicKey"] as JsonPrimitive).content)
            put("wrappedSecret", (s["wrappedSecret"] as JsonPrimitive).content)
            put("salt", (s["salt"] as JsonPrimitive).content)
            put("iterations", (s["iterations"] as JsonPrimitive).content.toInt())
            put("deviceId", "d")
        }

        override suspend fun send(method: String, server: String, path: String, token: String?, body: JsonObject?): JsonObject {
            calls += Call(method, path, token, body)
            fun text(o: JsonObject?, k: String) = (o?.get(k) as JsonPrimitive).content
            return when (path) {
                "/v1/login/config" -> buildJsonObject { put("registrationEnabled", false) }
                "/v1/login/captcha" -> buildJsonObject { put("id", "cap1"); put("svg", "<svg/>"); put("expiresIn", 300) }
                "/v1/login/captcha/verify" -> {
                    if (!captchaOk) throw RelayException("Captcha is wrong", 422, "captcha_invalid")
                    buildJsonObject { put("ticket", "tk-" + text(body, "scene")); put("expiresIn", 300) }
                }
                "/v1/login/register" -> {
                    if (body!!["captchaTicket"] == null) throw RelayException("Captcha is wrong", 422, "captcha_invalid")
                    stored = body
                    buildJsonObject { put("token", "tok-reg"); put("username", "alice"); put("deviceId", "d") }
                }
                "/v1/login/salt" -> buildJsonObject {
                    put("salt", (stored?.get("salt") as? JsonPrimitive)?.content ?: encodeBase64(ByteArray(16)))
                    put("iterations", (stored?.get("iterations") as? JsonPrimitive)?.content?.toInt() ?: 100_000)
                }
                "/v1/login/login" -> {
                    val s = stored
                    if (s == null || s["authKey"] != body!!["authKey"]) throw RelayException("invalid credentials", 401, "invalid_credentials")
                    if (totp) throw RelayException("2fa", 401, "2fa_required", "chal-1")
                    session(s, "tok-login")
                }
                "/v1/login/2fa" -> {
                    if (text(body, "totpCode") != "123456") throw RelayException("bad code", 401, "totp_invalid")
                    session(stored!!, "tok-2fa")
                }
                "/v1/login/secret" -> {
                    val s = stored!!
                    if (s["authKey"] != body!!["authKey"]) throw RelayException("invalid credentials", 401, "invalid_credentials")
                    buildJsonObject {
                        put("wrappedSecret", text(s, "wrappedSecret")); put("salt", text(s, "salt"))
                        put("iterations", (s["iterations"] as JsonPrimitive).content.toInt())
                    }
                }
                "/v1/login/password" -> {
                    val s = stored!!
                    if (s["authKey"] != body!!["authKey"]) throw RelayException("invalid credentials", 401, "invalid_credentials")
                    stored = JsonObject(s + mapOf(
                        "salt" to body["newSalt"]!!, "iterations" to body["newIterations"]!!,
                        "authKey" to body["newAuthKey"]!!, "wrappedSecret" to body["newWrappedSecret"]!!,
                    ))
                    buildJsonObject { put("ok", true); put("token", "tok-new") }
                }
                "/v1/account/me" -> {
                    if (!tokenValid) throw RelayException("unauthorized", 401)
                    buildJsonObject {
                        put("username", "alice"); put("nickname", "Al"); put("avatar", JsonNull); put("phone", "+8613800000000")
                        put("email", JsonNull); put("totpEnabled", true); put("createdAt", 1000L); put("lastLoginAt", 2000L); put("deviceId", "d")
                    }
                }
                "/v1/account/devices" -> buildJsonObject { put("devices", JsonArray(devices)) }
                else -> if (path.startsWith("/v1/account/devices/") || path == "/v1/account/logout" || path.startsWith("/v1/account/2fa/")) {
                    buildJsonObject { put("ok", true) }
                } else error(path)
            }
        }
    }

    private fun JsonObject?.str(key: String) = (this!![key] as JsonPrimitive).content

    @Test fun verifyThenTicketIsSentWithRegisterAndLogin() = runTest {
        val server = FakeServer()
        val login = RelayLogin(server, counter, fast)
        login.register("http://s", "alice", "pw-1", CaptchaAnswer("cap1", " AbC1 "), device)
        val v1 = server.calls.single { it.path == "/v1/login/captcha/verify" }.body
        assertEquals(setOf("id", "code", "scene"), v1!!.keys)
        assertEquals("cap1", v1.str("id"))
        assertEquals("AbC1", v1.str("code"))
        assertEquals("register", v1.str("scene"))
        val reg = server.calls.single { it.path == "/v1/login/register" }.body!!
        assertEquals("tk-register", reg.str("captchaTicket"))
        assertFalse(reg.containsKey("captchaId"))
        assertFalse(reg.containsKey("captchaCode"))
        assertEquals("dev_ABCDEFGH12345678", reg.str("deviceId"))
        assertEquals("Pixel 9", reg.str("deviceName"))
        assertEquals("android", reg.str("platform"))

        server.calls.clear()
        login.login("http://s", "alice", "pw-1", CaptchaAnswer("cap2", "ZZ99"), device)
        val v2 = server.calls.single { it.path == "/v1/login/captcha/verify" }.body
        assertEquals("cap2", v2.str("id"))
        assertEquals("ZZ99", v2.str("code"))
        assertEquals("login", v2.str("scene"))
        val body = server.calls.single { it.path == "/v1/login/login" }.body!!
        assertEquals("tk-login", body.str("captchaTicket"))
        assertFalse(body.containsKey("captchaId"))
        assertFalse(body.containsKey("captchaCode"))
        assertEquals("android", body.str("platform"))
        assertEquals("dev_ABCDEFGH12345678", body.str("deviceId"))
        // 先核验,再取 salt,最后登录
        assertEquals(listOf("/v1/login/captcha/verify", "/v1/login/salt", "/v1/login/login"), server.calls.map { it.path })
    }

    @Test fun failedVerifySendsNoSaltOrLoginRequest() = runTest {
        val server = FakeServer().apply { captchaOk = false }
        val login = RelayLogin(server, counter, fast)
        for (register in listOf(false, true)) {
            server.calls.clear()
            try {
                if (register) login.register("http://s", "alice", "pw", CaptchaAnswer("c", "x"), device)
                else login.login("http://s", "alice", "pw", CaptchaAnswer("c", "x"), device)
                fail()
            } catch (e: RelayException) {
                assertEquals(RelayFailure.CaptchaInvalid, e.failure)
            }
            assertEquals(listOf("/v1/login/captcha/verify"), server.calls.map { it.path })
        }
    }

    @Test fun failedLoginIsFollowedByAFreshCaptcha() = runTest {
        val server = FakeServer()
        val login = RelayLogin(server, counter, fast)
        login.register("http://s", "alice", "pw-1", CaptchaAnswer("c", "x"), device)
        server.calls.clear()
        // 模拟界面:登录失败后立刻重新取验证码
        var captcha = login.captcha("http://s")
        try {
            login.login("http://s", "alice", "wrong", CaptchaAnswer(captcha.id, "abcd"), device); fail()
        } catch (e: RelayException) {
            assertEquals(RelayFailure.InvalidCredentials, e.failure)
            captcha = login.captcha("http://s")
        }
        assertEquals(
            listOf("/v1/login/captcha", "/v1/login/captcha/verify", "/v1/login/salt", "/v1/login/login", "/v1/login/captcha"),
            server.calls.map { it.path },
        )
    }

    @Test fun captchaAndConfigAreFetched() = runTest {
        val server = FakeServer()
        val login = RelayLogin(server, counter, fast)
        val c = login.captcha("http://s/")
        assertEquals(Captcha("cap1", "<svg/>", 300), c)
        assertFalse(login.registrationEnabled("http://s"))
        assertTrue(server.calls.all { it.token == null })
    }

    @Test fun registerSuccessReturnsLoggedInAccount() = runTest {
        val server = FakeServer()
        val account = RelayLogin(server, counter, fast).register("http://s/", "alice", "pw-1", CaptchaAnswer("cap1", "abcd"), device)
        assertEquals("http://s", account.server)
        assertEquals("tok-reg", account.token)
        assertEquals(32, decodeBase64(account.secret, jensen.poem.happy.crypto.Base64Variant.Url).size)
    }

    @Test fun registerErrorsCarryServerCodes() = runTest {
        val server = FakeServer().apply { captchaOk = false }
        try {
            RelayLogin(server, counter, fast).register("http://s", "alice", "pw", CaptchaAnswer("c", "x"), device)
            fail()
        } catch (e: RelayException) {
            assertEquals("captcha_invalid", e.code)
            assertEquals(RelayFailure.CaptchaInvalid, e.failure)
        }
    }

    @Test fun twoFactorRequiredThenCompletesWithTotp() = runTest {
        val server = FakeServer()
        val login = RelayLogin(server, counter, fast)
        val registered = login.register("http://s", "alice", "pw-1", CaptchaAnswer("c", "x"), device)
        server.totp = true
        val challenge = try {
            login.login("http://s", "alice", "pw-1", CaptchaAnswer("c2", "y"), device); fail(); ""
        } catch (e: RelayException) {
            assertEquals(401, e.status)
            assertEquals(RelayFailure.TwoFactorRequired, e.failure)
            e.challenge!!
        }
        assertEquals("chal-1", challenge)
        try {
            login.loginTwoFactor("http://s", "pw-1", challenge, "000000"); fail()
        } catch (e: RelayException) {
            assertEquals(RelayFailure.TotpInvalid, e.failure)
            assertFalse(e.isTokenRejected)
        }
        val done = login.loginTwoFactor("http://s", "pw-1", challenge, " 123456 ")
        assertEquals("tok-2fa", done.token)
        assertEquals(registered.secret, done.secret)
        val sent = server.calls.last { it.path == "/v1/login/2fa" }.body
        assertEquals("chal-1", sent.str("challenge"))
        assertEquals("123456", sent.str("totpCode"))
    }

    @Test fun changePasswordRewrapsSameMasterSecret() = runTest {
        val server = FakeServer()
        val login = RelayLogin(server, counter, fast)
        val registered = login.register("http://s", "alice", "old-pw", CaptchaAnswer("c", "x"), device)
        val random = RandomSource { n -> ByteArray(n) { (it * 11 + 3).toByte() } }
        val api = AccountApi(server, registered, random, fast)

        val updated = api.changePassword("alice", "old-pw", "new-pw")
        assertEquals("tok-new", updated.token)
        assertEquals(registered.secret, updated.secret)
        // 带的是旧令牌
        assertEquals("tok-reg", server.calls.single { it.path == "/v1/login/secret" }.token)
        val pw = server.calls.single { it.path == "/v1/login/password" }
        assertEquals("tok-reg", pw.token)
        assertEquals(setOf("authKey", "newSalt", "newIterations", "newAuthKey", "newWrappedSecret"), pw.body!!.keys)
        assertFalse(pw.body.str("newSalt") == server.calls.first { it.path == "/v1/login/register" }.body.str("salt"))

        // 新密码能登录并解出同一个 masterSecret,旧密码不能
        val again = login.login("http://s", "alice", "new-pw", CaptchaAnswer("c", "x"), device)
        assertEquals(registered.secret, again.secret)
        try { login.login("http://s", "alice", "old-pw", CaptchaAnswer("c", "x"), device); fail() } catch (e: RelayException) { assertEquals(RelayFailure.InvalidCredentials, e.failure) }
    }

    @Test fun changePasswordWithWrongOldPasswordFailsBeforeChanging() = runTest {
        val server = FakeServer()
        val registered = RelayLogin(server, counter, fast).register("http://s", "alice", "old-pw", CaptchaAnswer("c", "x"), device)
        try {
            AccountApi(server, registered, counter, fast).changePassword("alice", "nope", "new-pw"); fail()
        } catch (e: RelayException) {
            assertEquals("invalid_credentials", e.code)
        }
        assertTrue(server.calls.none { it.path == "/v1/login/password" })
    }

    @Test fun profileAndDevicesAreParsed() = runTest {
        val server = FakeServer()
        server.devices += buildJsonObject {
            put("id", 7); put("name", "Pixel"); put("platform", "android"); put("ip", "1.2.3.4")
            put("lastLoginAt", 5L); put("lastSeenAt", 6L); put("createdAt", 4L); put("current", true)
        }
        val api = AccountApi(server, RelayAccount("http://s", "secret", "tok"), counter, fast)
        val me = api.me()
        assertEquals("Al", me.nickname)
        assertNull(me.email)
        assertTrue(me.totpEnabled)
        assertEquals(2000L, me.lastLoginAt)
        val d = api.devices().single()
        assertEquals("7", d.id)
        assertTrue(d.current)
        assertEquals("1.2.3.4", d.ip)
        api.removeDevice("8")
        val removed = server.calls.last()
        assertEquals("DELETE", removed.method)
        assertEquals("/v1/account/devices/8", removed.path)
        assertEquals("tok", removed.token)
    }

    @Test fun updateProfileSendsOnlyGivenFieldsAndNullClears() = runTest {
        val server = FakeServer()
        server.stored = null
        val api = AccountApi(server, RelayAccount("http://s", "s", "tok"), counter, fast)
        try { api.updateProfile(mapOf("nickname" to "X", "email" to null)) } catch (_: IllegalStateException) { /* 假服务器没有这个路径 */ }
        val call = server.calls.last()
        assertEquals("PUT", call.method)
        assertEquals(setOf("nickname", "email"), call.body!!.keys)
        assertEquals(JsonNull, call.body["email"])
    }

    @Test fun logoutIsBestEffort() = runTest {
        val failing = object : RelayHttp {
            override suspend fun get(server: String, path: String, token: String?) = JsonObject(emptyMap())
            override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject = throw RelayException("down")
        }
        AccountApi(failing, RelayAccount("http://s", "s", "tok")).logout() // 不抛
    }

    @Test fun unauthorizedOnAccountCallsMeansTokenRejected() = runTest {
        val server = FakeServer().apply { tokenValid = false }
        val api = AccountApi(server, RelayAccount("http://s", "s", "tok"), counter, fast)
        try { api.me(); fail() } catch (e: RelayException) {
            assertTrue(e.isTokenRejected)
            assertEquals(RelayFailure.TokenRejected, e.failure)
        }
    }

    @Test fun errorCodesMapToFailures() {
        fun f(status: Int?, code: String?) = RelayException("x", status, code).failure
        assertEquals(RelayFailure.UsernameTaken, f(409, "username_taken"))
        assertEquals(RelayFailure.RegistrationDisabled, f(403, "registration_disabled"))
        assertEquals(RelayFailure.InvalidInput, f(422, "invalid_input"))
        assertEquals(RelayFailure.AccountDisabled, f(403, "account_disabled"))
        assertEquals(RelayFailure.TooManyAttempts, f(429, "too_many_attempts"))
        assertEquals(RelayFailure.ChallengeExpired, f(401, "challenge_expired"))
        assertEquals(RelayFailure.InvalidCredentials, f(401, "invalid_credentials"))
        assertEquals(RelayFailure.Network, f(null, null))
        assertEquals(RelayFailure.Other, f(500, null))
        assertFalse(RelayException("x", 401, "totp_invalid").isTokenRejected)
        assertTrue(RelayException("x", 401, null).isTokenRejected)
    }

    private class MemoryIdStore(override var deviceId: String? = null) : DeviceIdStore

    @Test fun deviceIdIsGeneratedOnceAndPersisted() {
        val store = MemoryIdStore()
        var n = 0
        val random = RandomSource { size -> ByteArray(size) { (n++ * 7).toByte() } }
        val first = DeviceIds.load(store, random)
        assertTrue(DeviceIds.isValid(first))
        assertEquals(first, store.deviceId)
        assertEquals(first, DeviceIds.load(store, random)) // 第二次不重新生成
        assertEquals(first, DeviceIds.load(MemoryIdStore(first), random))
        // 存的值不合法就换一个合法的
        val bad = MemoryIdStore("short")
        assertTrue(DeviceIds.isValid(DeviceIds.load(bad, random)))
        assertNotNull(bad.deviceId)
        assertEquals("Android", DeviceIds.deviceName(" "))
        assertEquals(64, DeviceIds.deviceName("x".repeat(100)).length)
    }
}
