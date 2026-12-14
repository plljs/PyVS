package jensen.poem.happy.link

import kotlinx.serialization.Serializable
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

/** 手机在中继上的身份:账号主密钥和服务器给的令牌。都是秘密,toString 不带。 */
@Serializable
data class RelayAccount(val server: String, val secret: String, val token: String) {
    override fun toString() = "RelayAccount(server=$server)"
}

/**
 * 中继请求失败。[status] 是 HTTP 码(网络错误为 null);[code] 是服务器 body 里的机器可读 `code`(没有为 null);
 * [challenge] 只在 401 `2fa_required` 时有。message 是给人看的英文句子。
 */
class RelayException(
    message: String, val status: Int? = null, val code: String? = null, val challenge: String? = null,
    /** 账号被封禁时:解封时间(毫秒时间戳,null = 永久)和原因 */
    val bannedUntil: Long? = null, val banReason: String? = null,
    /** Server-enforced resend delay in seconds; never infer it from translated text. */
    val retryAfter: Int? = null,
) : Exception(message)

/** 中继的 HTTP:每个调用一次往返,401/403 是令牌失效。 */
interface RelayHttp {
    suspend fun get(server: String, path: String, token: String?): JsonObject
    suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject

    /**
     * 不带令牌的 POST(账号登录/注册)。非 2xx 抛 [RelayException],`status` 是 HTTP 码,
     * message 是服务器 body 里的 `error`(没有就是通用说法)——401/403 在这里是"用户名或密码不对",不是令牌失效。
     */
    suspend fun postAnonymous(server: String, path: String, body: JsonObject): JsonObject = post(server, path, null, body)

    /**
     * 账号接口用的通用请求(GET/POST/PUT/DELETE,带或不带令牌)。非 2xx 抛 [RelayException],
     * 带服务器给的 `code`——401 在这里不一定是令牌失效(见 [RelayException.isTokenRejected])。
     * 默认实现只支持 GET/POST,转给 [get]/[post]。
     */
    suspend fun send(method: String, server: String, path: String, token: String?, body: JsonObject? = null): JsonObject = when (method) {
        "GET" -> get(server, path, token)
        "POST" -> post(server, path, token, body ?: JsonObject(emptyMap()))
        else -> throw RelayException("Unsupported method $method")
    }
}

/** 已登录接口返回的 401 是"令牌失效"(被禁用、被踢下线、设备被移除),不是"密码/验证码不对"。 */
val RelayException.isTokenRejected: Boolean
    get() = status == 401 && code !in NOT_A_REVOKE_CODES

private val NOT_A_REVOKE_CODES = setOf("invalid_credentials", "totp_invalid", "2fa_required", "challenge_expired", "captcha_invalid")

/** 默认实现,走 OkHttp。 */
class OkRelayHttp(private val client: okhttp3.OkHttpClient = okhttp3.OkHttpClient()) : RelayHttp {
    /**
     * Capture a request-bound renewal handler before HTTP starts. The owner checks the server,
     * token and account lifetime when accepting X-Relay-Renewed-Token; null opts out.
     */
    @Volatile var prepareTokenRenewal: ((server: String, token: String) -> ((renewed: String) -> Unit)?)? = null

    override suspend fun get(server: String, path: String, token: String?) = call(null, server, path, token, null)
    override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = call(null, server, path, token, body)
    override suspend fun postAnonymous(server: String, path: String, body: JsonObject) = call(null, server, path, null, body, readErrors = true)
    override suspend fun send(method: String, server: String, path: String, token: String?, body: JsonObject?) =
        call(method, server, path, token, body, readErrors = true)

    private suspend fun call(method: String?, server: String, path: String, token: String?, body: JsonObject?, readErrors: Boolean = false): JsonObject {
        val acceptRenewal = runCatching { token?.let { prepareTokenRenewal?.invoke(server, it) } }.getOrNull()
        return kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            val builder = okhttp3.Request.Builder().url(server.trimEnd('/') + path)
                .header("X-Happy-Client", "poem-android")
            if (token != null) builder.header("Authorization", "Bearer $token")
            val requestBody = body?.toString()?.toRequestBody("application/json".toMediaType())
            when (method) {
                "PUT" -> builder.put(requestBody ?: "{}".toRequestBody("application/json".toMediaType()))
                "DELETE" -> if (requestBody != null) builder.delete(requestBody) else builder.delete()
                "POST" -> builder.post(requestBody ?: "{}".toRequestBody("application/json".toMediaType()))
                "GET" -> builder.get()
                else -> if (requestBody != null) builder.post(requestBody) else builder.get()
            }
            val response = try {
                // SMTP delivery can outlast OkHttp's default ten-second read timeout.
                // Keep the larger budget local to email delivery, not polling or chat.
                val requestClient = if (path == "/v1/login/email/code" || path == "/v1/account/email/code")
                    client.newBuilder().readTimeout(35, java.util.concurrent.TimeUnit.SECONDS)
                        .callTimeout(40, java.util.concurrent.TimeUnit.SECONDS).build()
                else client
                requestClient.newCall(builder.build()).execute()
            } catch (e: java.io.IOException) {
                throw RelayException("Could not reach the server: ${e.message}")
            }
            response.use { r ->
                currentCoroutineContext().ensureActive()
                // 续期令牌:只在请求本身成功、且确实带了令牌时接受;长度和格式不对的一律忽略
                if (token != null && r.isSuccessful) {
                    r.header("X-Relay-Renewed-Token")?.takeIf { it.length in 20..2048 && it.count { c -> c == '.' } == 2 && it != token }
                        ?.let { renewed -> runCatching { acceptRenewal?.invoke(renewed) } }
                }
                val text = r.body?.string().orEmpty()
                if (readErrors && !r.isSuccessful) {
                    val parsed = try { Json.parseToJsonElement(text).jsonObject } catch (_: Exception) { null }
                    fun field(name: String) = (parsed?.get(name) as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { it.isString }?.content
                    val until = (parsed?.get("bannedUntil") as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { !it.isString }?.content?.toLongOrNull()
                    val retryAfter = (parsed?.get("retryAfter") as? kotlinx.serialization.json.JsonPrimitive)
                        ?.takeIf { !it.isString }?.content?.toIntOrNull()?.takeIf { it in 0..86400 }
                        ?: r.header("Retry-After")?.toIntOrNull()?.takeIf { it in 0..86400 }
                    throw RelayException(field("error")?.takeIf { it.isNotBlank() } ?: "The server answered ${r.code}", r.code, field("code"), field("challenge"), until, field("reason"), retryAfter)
                }
                if (r.code == 401 || r.code == 403) throw RelayException("The server no longer accepts this phone", r.code)
                if (!r.isSuccessful) throw RelayException("The server answered ${r.code}", r.code)
                if (text.isBlank()) JsonObject(emptyMap()) else Json.parseToJsonElement(text).jsonObject
            }
        }
    }

}
