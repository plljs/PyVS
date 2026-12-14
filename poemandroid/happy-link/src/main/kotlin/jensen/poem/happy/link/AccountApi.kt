package jensen.poem.happy.link

import jensen.poem.happy.crypto.RandomSource
import jensen.poem.happy.crypto.SecureRandomSource
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

/** 这台设备的信息,登录/注册都要带。[deviceId] 16~64 位 `[A-Za-z0-9_-]`,首次运行生成并持久保存。 */
data class DeviceInfo(
    val deviceId: String, val deviceName: String, val platform: String = "android",
    val osName: String? = null, val osVersion: String? = null, val appVersion: String? = null, val userAgent: String? = null,
)

/** 保存 deviceId 的地方(手机上是 SharedPreferences)。 */
interface DeviceIdStore {
    var deviceId: String?
}

object DeviceIds {
    private const val ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-"
    private val valid = Regex("^[A-Za-z0-9_-]{16,64}$")

    fun isValid(id: String?) = id != null && valid.matches(id)

    /** 取已保存的 deviceId;没有(或不合法)就生成一个随机的并保存,之后每次都是同一个。 */
    fun load(store: DeviceIdStore, random: RandomSource = SecureRandomSource): String {
        store.deviceId?.takeIf(::isValid)?.let { return it }
        val bytes = random.nextBytes(24)
        val id = String(CharArray(24) { ALPHABET[bytes[it].toInt() and 63] })
        store.deviceId = id
        return id
    }

    fun deviceName(model: String?): String = (model?.trim().orEmpty().ifEmpty { "Android" }).take(64)
}

/** 服务器给的图片验证码:[svg] 是 SVG 源码。 */
data class Captcha(val id: String, val svg: String, val expiresIn: Int = 300)

/** 用户对验证码的回答。 */
data class CaptchaAnswer(val id: String, val code: String)

/** 把服务器的机器可读 `code`(和 HTTP 码)归成界面要区分的几类,界面按它选本地化文案。 */
enum class RelayFailure {
    CaptchaInvalid, UsernameTaken, RegistrationDisabled, InvalidInput, InvalidCredentials, AccountDisabled, AccountBanned,
    TooManyAttempts, TotpInvalid, ChallengeExpired, TwoFactorRequired, TokenRejected, Network, Other,
}

val RelayException.failure: RelayFailure
    get() = when (code) {
        "captcha_invalid" -> RelayFailure.CaptchaInvalid
        "username_taken" -> RelayFailure.UsernameTaken
        "registration_disabled" -> RelayFailure.RegistrationDisabled
        "invalid_input" -> RelayFailure.InvalidInput
        "invalid_credentials" -> RelayFailure.InvalidCredentials
        "account_disabled" -> RelayFailure.AccountDisabled
        "account_banned" -> RelayFailure.AccountBanned
        "too_many_attempts" -> RelayFailure.TooManyAttempts
        "totp_invalid" -> RelayFailure.TotpInvalid
        "challenge_expired" -> RelayFailure.ChallengeExpired
        "2fa_required" -> RelayFailure.TwoFactorRequired
        else -> when {
            isTokenRejected -> RelayFailure.TokenRejected
            status == null -> RelayFailure.Network
            status == 409 -> RelayFailure.UsernameTaken
            status == 429 -> RelayFailure.TooManyAttempts
            else -> RelayFailure.Other
        }
    }

internal fun JsonObjectBuilder.putTicketAndDevice(ticket: String?, device: DeviceInfo?) {
    if (ticket != null) put("captchaTicket", ticket)
    if (device != null) {
        put("deviceId", device.deviceId)
        put("deviceName", device.deviceName.take(64))
        put("platform", device.platform)
        device.osName?.let { put("osName", it.take(32)) }
        device.osVersion?.let { put("osVersion", it.take(64)) }
        device.appVersion?.let { put("appVersion", it.take(32)) }
        device.userAgent?.let { put("userAgent", it.take(255)) }
    }
}

internal fun JsonObject.text(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content
internal fun JsonObject.int(key: String): Int = (this[key] as? JsonPrimitive)?.intOrNull ?: throw RelayException("The server answer is missing $key")
internal fun decodeField(o: JsonObject, key: String): ByteArray {
    val text = o.text(key) ?: throw RelayException("The server answer is missing $key")
    return try { decodeBase64(text) } catch (_: IllegalArgumentException) { throw RelayException("The server answer is malformed") }
}

/** `GET /v1/account/me` 的内容。时间是毫秒时间戳;可选字段没有时为 null。 */
data class AccountProfile(
    val username: String, val nickname: String?, val avatar: String?, val phone: String?, val email: String?,
    val totpEnabled: Boolean, val createdAt: Long?, val lastLoginAt: Long?, val deviceId: String?,
    val emailVerified: Boolean = false,
)

data class TwoFactorSetup(val secret: String, val otpauthUrl: String)

/** 登录设备列表的一项。[id] 是服务器的设备序号(数字,这里当文字存)。 */
data class AccountDevice(
    val id: String, val name: String, val platform: String, val ip: String?,
    val lastLoginAt: Long?, val lastSeenAt: Long?, val createdAt: Long?, val current: Boolean,
)

/**
 * 已登录的账号接口(带 Bearer 令牌)。令牌失效时抛 [RelayException],[isTokenRejected] 为真,调用方应清本地账号回登录。
 */
class AccountApi(
    private val http: RelayHttp,
    private val account: RelayAccount,
    private val random: RandomSource = SecureRandomSource,
    private val iterations: Int = LoginCrypto.ITERATIONS,
    /** The host can invalidate a multi-step operation when its local login lifetime ends. */
    private val beforeRequest: suspend () -> Unit = {},
) {
    private suspend fun checkRequest() {
        currentCoroutineContext().ensureActive()
        beforeRequest()
    }

    private suspend fun call(method: String, path: String, body: JsonObject? = null): JsonObject {
        checkRequest()
        return http.send(method, account.server, path, account.token, body).also { checkRequest() }
    }

    suspend fun me(): AccountProfile {
        return profile(call("GET", "/v1/account/me"))
    }

    /** [fields] 里出现的键才会改:值为 null 或空串=清空。键:nickname / avatar / phone / email。 */
    suspend fun updateProfile(fields: Map<String, String?>): AccountProfile {
        val body = buildJsonObject {
            for ((k, v) in fields) if (v == null) put(k, JsonNull) else put(k, v)
        }
        return profile(call("PUT", "/v1/account/me", body))
    }

    suspend fun setupTwoFactor(): TwoFactorSetup {
        val a = call("POST", "/v1/account/2fa/setup", JsonObject(emptyMap()))
        return TwoFactorSetup(
            a.text("secret") ?: throw RelayException("The server answer is missing secret"),
            a.text("otpauthUrl").orEmpty(),
        )
    }

    suspend fun enableTwoFactor(code: String, proof: EmailProof? = null) { call("POST", "/v1/account/2fa/enable", buildJsonObject { put("code", code.trim()); putEmailProof(proof) }) }
    suspend fun disableTwoFactor(code: String, proof: EmailProof? = null) { call("POST", "/v1/account/2fa/disable", buildJsonObject { put("code", code.trim()); putEmailProof(proof) }) }

    suspend fun requestEmailCode(purpose: String, email: String? = null): EmailChallenge =
        emailChallenge(call("POST", "/v1/account/email/code", emailCodeBody(purpose, email)))

    suspend fun bindEmail(email: String, proof: EmailProof, oldProof: EmailProof? = null): Pair<AccountProfile, RelayAccount> {
        val answer = call("POST", "/v1/account/email/bind", buildJsonObject {
            put("email", email.trim()); putEmailProof(proof)
            oldProof?.let { put("oldEmailChallengeId", it.challengeId); put("oldEmailCode", it.code.trim()) }
        })
        val token = answer.text("token") ?: throw RelayException("The server did not return a token")
        return profile(answer) to account.copy(token = token)
    }

    suspend fun devices(): List<AccountDevice> {
        val list = call("GET", "/v1/account/devices")["devices"] as? JsonArray ?: return emptyList()
        return list.mapNotNull { el ->
            val o = el as? JsonObject ?: return@mapNotNull null
            val id = (o["id"] as? JsonPrimitive)?.content ?: return@mapNotNull null
            AccountDevice(
                id, o.text("name").orEmpty(), o.text("platform").orEmpty(), o.text("ip"),
                o.long("lastLoginAt"), o.long("lastSeenAt"), o.long("createdAt"),
                (o["current"] as? JsonPrimitive)?.booleanOrNull ?: false,
            )
        }
    }

    suspend fun removeDevice(id: String) { call("DELETE", "/v1/account/devices/$id") }

    /** best-effort 退出当前设备:失败也不抛(调用方照常清本地账号)。 */
    suspend fun logout() {
        try {
            call("POST", "/v1/account/logout", JsonObject(emptyMap()))
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Exception) {
        }
    }

    /**
     * 改密码:用旧密码从服务器取回包装过的主密钥并解开,再用新随机 salt 和新密码重新派生、包装、提交。
     * 成功返回换了新令牌的账号(调用方要保存);其他设备会被服务器下线。旧密码不对是 `invalid_credentials`。
     */
    suspend fun changePassword(username: String, oldPassword: String, newPassword: String, proof: EmailProof? = null): RelayAccount {
        if (oldPassword.isEmpty() || newPassword.isEmpty()) throw RelayException("Enter a password")
        if (proof != null && !validNewAccountPassword(newPassword)) throw RelayException("Use 8–64 characters with letters and numbers, without spaces", 422, "password_invalid")
        checkRequest()
        val saltAnswer = http.postAnonymous(account.server, "/v1/login/salt", buildJsonObject { put("username", username) })
        checkRequest()
        val oldSalt = decodeField(saltAnswer, "salt")
        val oldIter = saltAnswer.int("iterations")
        if (!LoginCrypto.iterationsAcceptable(oldIter)) throw RelayException("The server sent unsupported login settings")
        val old = withContext(Dispatchers.Default) { LoginCrypto.derive(oldPassword, oldSalt, oldIter) }
        val secretAnswer = call("POST", "/v1/login/secret", buildJsonObject { put("authKey", encodeBase64(old.authKey)) })
        val wrapSalt = decodeField(secretAnswer, "salt")
        val wrapIter = secretAnswer.int("iterations")
        if (!LoginCrypto.iterationsAcceptable(wrapIter)) throw RelayException("The server sent unsupported login settings")
        val wrapKey = if (wrapSalt.contentEquals(oldSalt) && wrapIter == oldIter) old.wrapKey
        else withContext(Dispatchers.Default) { LoginCrypto.derive(oldPassword, wrapSalt, wrapIter) }.wrapKey
        val wrapped = secretAnswer.text("wrappedSecret") ?: throw RelayException("The server did not return the account key")
        val master = LoginCrypto.unwrap(wrapped, wrapKey)?.takeIf { it.size == 32 }
            ?: throw RelayException("Could not unlock the account key. Wrong password?", null, "unwrap_failed")
        val newSalt = random.nextBytes(LoginCrypto.SALT_BYTES)
        val fresh = withContext(Dispatchers.Default) { LoginCrypto.derive(newPassword, newSalt, iterations) }
        val answer = call("POST", "/v1/login/password", buildJsonObject {
            putEmailProof(proof)
            put("authKey", encodeBase64(old.authKey))
            put("newSalt", encodeBase64(newSalt))
            put("newIterations", iterations)
            put("newAuthKey", encodeBase64(fresh.authKey))
            put("newWrappedSecret", LoginCrypto.wrap(master, fresh.wrapKey, random))
        })
        val token = answer.text("token") ?: throw RelayException("The server did not return a token")
        return account.copy(token = token)
    }

    private fun JsonObject.long(key: String): Long? = (this[key] as? JsonPrimitive)?.longOrNull

    /** Decode an already-authenticated local profile for immediate display. */
    fun profile(o: JsonObject) = AccountProfile(
        username = o.text("username").orEmpty(), nickname = o.text("nickname"), avatar = o.text("avatar"),
        phone = o.text("phone"), email = o.text("email"),
        emailVerified = (o["emailVerified"] as? JsonPrimitive)?.booleanOrNull ?: false,
        totpEnabled = (o["totpEnabled"] as? JsonPrimitive)?.booleanOrNull ?: false,
        createdAt = o.long("createdAt"), lastLoginAt = o.long("lastLoginAt"), deviceId = o.text("deviceId"),
    )
}
