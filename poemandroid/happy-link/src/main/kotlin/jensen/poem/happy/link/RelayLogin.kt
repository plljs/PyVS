package jensen.poem.happy.link

import jensen.poem.happy.crypto.AuthChallenge
import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.RandomSource
import jensen.poem.happy.crypto.SecureRandomSource
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.encodeBase64
import jensen.poem.happy.crypto.encryptBox
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.put
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/** 账号登录协议 v1 的密钥部分(纯函数,有测试):PBKDF2 派生 authKey/wrapKey,AES-256-GCM 包装 masterSecret。 */
object LoginCrypto {
    const val ITERATIONS = 210_000
    const val SALT_BYTES = 16
    private const val MIN_ITERATIONS = 100_000
    private const val MAX_ITERATIONS = 2_000_000

    class Keys(val authKey: ByteArray, val wrapKey: ByteArray)

    /** PBKDF2-HMAC-SHA256,密码按 UTF-8,输出 64 字节:前 32 是 authKey(上传),后 32 是 wrapKey(只在本地)。 */
    fun derive(password: String, salt: ByteArray, iterations: Int = ITERATIONS): Keys {
        val dk = pbkdf2(password.toByteArray(Charsets.UTF_8), salt, iterations, 64)
        return Keys(dk.copyOfRange(0, 32), dk.copyOfRange(32, 64))
    }

    fun pbkdf2(password: ByteArray, salt: ByteArray, iterations: Int, length: Int): ByteArray {
        require(iterations >= 1) { "iterations" }
        require(password.isNotEmpty()) { "password" }
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(password, "HmacSHA256"))
        val out = ByteArray(length)
        var block = 1
        var offset = 0
        while (offset < length) {
            mac.update(salt)
            mac.update(byteArrayOf((block ushr 24).toByte(), (block ushr 16).toByte(), (block ushr 8).toByte(), block.toByte()))
            var u = mac.doFinal()
            val t = u.copyOf()
            for (i in 1 until iterations) {
                u = mac.doFinal(u)
                for (j in t.indices) t[j] = (t[j].toInt() xor u[j].toInt()).toByte()
            }
            val n = minOf(t.size, length - offset)
            System.arraycopy(t, 0, out, offset, n)
            offset += n
            block++
        }
        return out
    }

    /** 标准 base64( nonce(12) || 密文 || tag(16) )。 */
    fun wrap(masterSecret: ByteArray, wrapKey: ByteArray, random: RandomSource = SecureRandomSource): String {
        require(wrapKey.size == 32) { "wrapKey" }
        val nonce = random.nextBytes(12)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(wrapKey, "AES"), GCMParameterSpec(128, nonce))
        return encodeBase64(nonce + cipher.doFinal(masterSecret))
    }

    /** 解不开(密码错、被改过)返回 null。 */
    fun unwrap(wrapped: String, wrapKey: ByteArray): ByteArray? {
        if (wrapKey.size != 32) return null
        return try {
            val bundle = decodeBase64(wrapped)
            if (bundle.size < 12 + 16) return null
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(wrapKey, "AES"), GCMParameterSpec(128, bundle, 0, 12))
            cipher.doFinal(bundle, 12, bundle.size - 12)
        } catch (_: java.security.GeneralSecurityException) {
            null
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    fun iterationsAcceptable(n: Int) = n in MIN_ITERATIONS..MAX_ITERATIONS
}

/**
 * 账号登录/注册(`/v1/login` 下的接口)。成功后得到 [RelayAccount],和扫码配对后的账号结构相同。
 * 失败抛 [RelayException],message 是给人看的英文句子,`status` 是 HTTP 码(网络错误为 null),`code` 是服务器的机器可读码。
 * 登录需要两步验证时抛 `code == "2fa_required"` 的 [RelayException],`challenge` 里是质询,之后调 [loginTwoFactor]。
 * 密钥派生(PBKDF2 21 万轮)放在 Dispatchers.Default,不卡界面线程。
 */
class RelayLogin(
    private val http: RelayHttp,
    private val random: RandomSource = SecureRandomSource,
    private val iterations: Int = LoginCrypto.ITERATIONS,
    private val beforeRequest: suspend () -> Unit = {},
) {
    private val nameRule = Regex("^[A-Za-z0-9_.-]{3,32}$")

    private suspend fun request(block: suspend () -> JsonObject): JsonObject {
        currentCoroutineContext().ensureActive()
        beforeRequest()
        return block().also {
            currentCoroutineContext().ensureActive()
            beforeRequest()
        }
    }

    /** `GET /v1/login/config`:服务器是否开放注册(取不到字段时当作开放)。 */
    suspend fun registrationEnabled(server: String): Boolean {
        val answer = request { http.send("GET", serverBase(server), "/v1/login/config", null) }
        return (answer["registrationEnabled"] as? JsonPrimitive)?.booleanOrNull ?: true
    }

    /** `GET /v1/login/captcha`:每次取一张新的(验证码一次性)。 */
    suspend fun captcha(server: String): Captcha {
        val answer = request { http.send("GET", serverBase(server), "/v1/login/captcha", null) }
        val id = answer.text("id") ?: throw RelayException("The server did not return a captcha")
        val svg = answer.text("svg") ?: throw RelayException("The server did not return a captcha")
        return Captcha(id, svg, (answer["expiresIn"] as? JsonPrimitive)?.intOrNull ?: 300)
    }

    /**
     * `POST /v1/login/captcha/verify`:统一核验验证码,换一次性凭证(ticket)。验证码无论对错都已作废。
     * 错/过期抛 `captcha_invalid` 的 [RelayException]。[scene] 为 "login" 或 "register"。
     */
    suspend fun verifyCaptcha(server: String, answer: CaptchaAnswer, scene: String): String {
        val reply = request { http.postAnonymous(serverBase(server), "/v1/login/captcha/verify", buildJsonObject {
            put("id", answer.id)
            put("code", answer.code.trim())
            put("scene", scene)
        }) }
        return reply.text("ticket") ?: throw RelayException("The server did not return a captcha ticket")
    }

    /** [captcha] 不为空时先核验(失败就直接抛出,不做密钥派生也不发 salt/login 请求),再带 ticket 登录。 */
    suspend fun login(
        server: String, username: String, password: String,
        captcha: CaptchaAnswer? = null, device: DeviceInfo? = null,
    ): RelayAccount {
        val base = checked(server, username, password)
        val ticket = captcha?.let { verifyCaptcha(base, it, "login") }
        val saltAnswer = request { http.postAnonymous(base, "/v1/login/salt", buildJsonObject { put("username", username) }) }
        val salt = decodeField(saltAnswer, "salt")
        val iter = saltAnswer.int("iterations")
        if (!LoginCrypto.iterationsAcceptable(iter)) throw RelayException("The server sent unsupported login settings")
        val keys = derive(password, salt, iter)
        val answer = try {
            request { http.postAnonymous(base, "/v1/login/login", buildJsonObject {
                put("username", username)
                put("authKey", encodeBase64(keys.authKey))
                putTicketAndDevice(ticket, device)
            }) }
        } catch (e: RelayException) {
            throw loginFailure(e)
        }
        return finishLogin(base, password, answer, salt, iter, keys.wrapKey)
    }

    /** 登录收到 `2fa_required` 后,带质询和 6 位验证码完成登录(`POST /v1/login/2fa`)。 */
    suspend fun loginTwoFactor(server: String, password: String, challenge: String, totpCode: String): RelayAccount {
        val base = serverBase(server)
        if (password.isEmpty()) throw RelayException("Enter a password")
        val answer = try {
            request { http.postAnonymous(base, "/v1/login/2fa", buildJsonObject {
                put("challenge", challenge)
                put("totpCode", totpCode.trim())
            }) }
        } catch (e: RelayException) {
            throw loginFailure(e)
        }
        return finishLogin(base, password, answer, null, 0, null)
    }

    private fun loginFailure(e: RelayException): RelayException = when {
        e.code == "2fa_required" -> e
        e.status == 401 && e.code == null -> RelayException("Wrong username or password", 401, "invalid_credentials")
        else -> e
    }

    private suspend fun finishLogin(base: String, password: String, answer: JsonObject, knownSalt: ByteArray?, knownIter: Int, knownWrapKey: ByteArray?): RelayAccount {
        val token = answer.text("token") ?: throw RelayException("The server did not return a token")
        // 账号的 salt/iterations 以服务器返回的为准(正常和 /salt 一致)
        val accountSalt = decodeField(answer, "salt")
        val accountIter = answer.int("iterations")
        if (!LoginCrypto.iterationsAcceptable(accountIter)) throw RelayException("The server sent unsupported login settings")
        val wrapKey = if (knownWrapKey != null && knownSalt != null && accountSalt.contentEquals(knownSalt) && accountIter == knownIter) knownWrapKey
        else derive(password, accountSalt, accountIter).wrapKey
        val wrapped = answer.text("wrappedSecret") ?: throw RelayException("The server did not return the account key")
        val secret = LoginCrypto.unwrap(wrapped, wrapKey)?.takeIf { it.size == 32 }
            ?: throw RelayException("Could not unlock the account key. Wrong password?", null, "unwrap_failed")
        return RelayAccount(base, encodeBase64(secret, Base64Variant.Url), token)
    }

    suspend fun register(
        server: String, username: String, password: String,
        captcha: CaptchaAnswer? = null, device: DeviceInfo? = null,
        email: String? = null, emailProof: EmailProof? = null,
    ): RelayAccount {
        val base = checked(server, username, password)
        if (email != null || emailProof != null) {
            if (!validAccountEmail(email.orEmpty())) throw RelayException("Enter a valid email address", 422, "email_invalid")
            if (!validNewAccountPassword(password)) throw RelayException("Use 8–64 characters with letters and numbers, without spaces", 422, "password_invalid")
            if (emailProof == null) throw RelayException("Enter your email verification code", 422, "email_code_invalid")
        }
        val ticket = captcha?.let { verifyCaptcha(base, it, "register") }
        val secret = random.nextBytes(32)
        val salt = random.nextBytes(LoginCrypto.SALT_BYTES)
        val keys = derive(password, salt, iterations)
        val challenge = AuthChallenge.create(secret, random)
        val answer = try {
            request { http.postAnonymous(base, "/v1/login/register", buildJsonObject {
                put("username", username)
                email?.let { put("email", it.trim()) }
                putEmailProof(emailProof)
                put("salt", encodeBase64(salt))
                put("iterations", iterations)
                put("authKey", encodeBase64(keys.authKey))
                put("wrappedSecret", LoginCrypto.wrap(secret, keys.wrapKey, random))
                put("publicKey", encodeBase64(challenge.publicKey))
                put("challenge", encodeBase64(challenge.challenge))
                put("signature", encodeBase64(challenge.signature))
                putTicketAndDevice(ticket, device)
            }) }
        } catch (e: RelayException) {
            if (e.status == 409 && e.code == null) throw RelayException("This username is already taken", 409, "username_taken")
            throw e
        }
        val token = answer.text("token") ?: throw RelayException("The server did not return a token")
        return RelayAccount(base, encodeBase64(secret, Base64Variant.Url), token)
    }

    private suspend fun derive(password: String, salt: ByteArray, iter: Int) =
        withContext(Dispatchers.Default) { LoginCrypto.derive(password, salt, iter) }

    suspend fun requestEmailCode(server: String, email: String, purpose: String): EmailChallenge = emailChallenge(request {
        if (!validAccountEmail(email)) throw RelayException("Enter a valid email address", 422, "email_invalid")
        http.postAnonymous(serverBase(server), "/v1/login/email/code", emailCodeBody(purpose, email))
    })

    suspend fun resetPassword(server: String, email: String, password: String, proof: EmailProof) {
        if (!validNewAccountPassword(password)) throw RelayException("Use 8–64 characters with letters and numbers, without spaces", 422, "password_invalid")
        if (!validAccountEmail(email)) throw RelayException("Enter a valid email address", 422, "email_invalid")
        val base = serverBase(server)
        val config = request { http.send("GET", base, "/v1/login/email/key", null) }
        val publicKey = decodeField(config, "publicKey")
        if (publicKey.size != 32) throw RelayException("Invalid email recovery key")
        val plain = password.toByteArray(Charsets.UTF_8)
        val encrypted = try { encryptBox(plain, publicKey) } finally { plain.fill(0) }
        request { http.postAnonymous(base, "/v1/login/email/reset-password", buildJsonObject {
            put("email", email.trim())
            put("encryptedPassword", encodeBase64(encrypted))
            putEmailProof(proof)
        }) }
    }

    private fun serverBase(server: String): String {
        val base = server.trim().trimEnd('/')
        if (!base.startsWith("http://") && !base.startsWith("https://")) throw RelayException("Enter the server address, starting with http:// or https://")
        return base
    }

    private fun checked(server: String, username: String, password: String): String {
        val base = serverBase(server)
        if (!nameRule.matches(username)) throw RelayException("Username must be 3-32 characters: letters, digits, _ . -")
        if (password.isEmpty()) throw RelayException("Enter a password")
        return base
    }
}
