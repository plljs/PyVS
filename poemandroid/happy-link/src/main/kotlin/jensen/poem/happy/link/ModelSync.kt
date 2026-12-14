package jensen.poem.happy.link

import jensen.poem.happy.crypto.Aes256Gcm
import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.RandomSource
import jensen.poem.happy.crypto.SecureRandomSource
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.deriveKey
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** 电脑同步来的一个供应商(协议见 MODEL_SYNC_PROTOCOL.md)。apiKey 是明文,只在内存里;toString 不带它。 */
@Serializable
data class SyncProfile(
    val id: String,
    val name: String = "",
    val kind: String = "openai-compat",
    val baseUrl: String = "",
    val apiKey: String = "",
    val model: String = "",
    val models: List<String> = emptyList(),
    /** 电脑 ApiProfile 的其余字段(max_tokens、temperature、价格、model_settings 等),手机不认识,原样保留。 */
    val extra: JsonObject? = null,
) {
    override fun toString() = "SyncProfile(id=$id, name=$name, kind=$kind)"
}

@Serializable
data class SyncPayload(
    val v: Int = 1,
    val updatedAt: Long = 0,
    val device: String = "",
    val activeProfileId: String? = null,
    val profiles: List<SyncProfile> = emptyList(),
)

/** 一次拉取的结果。 */
sealed interface ModelSyncResult {
    data class Synced(val payload: SyncPayload) : ModelSyncResult
    /** 电脑还没同步过(服务器上没有这个键)。 */
    data object NotSynced : ModelSyncResult
    /** 有数据但解不开:两端密钥不一致,或数据损坏。 */
    data object KeyMismatch : ModelSyncResult
}

/** 手机发消息时在 meta.model 里指定的电脑供应商和模型。 */
@Serializable
data class ComputerModelPick(val profileId: String, val model: String, val reasoningEffort: String? = null)

object ModelSync {
    const val KV_KEY = "sync:models:v1"
    /** 电脑端密文最前面的版本字节 */
    private const val VERSION_BYTE: Byte = 0
    private val json = Json { ignoreUnknownKeys = true }

    /**
     * 发消息时放进 `meta.model` 的对象:`{profileId, model}`。手机上改过这个供应商(地址、Key、接口类型和电脑同步来的不一样,
     * 或是手机上自己加的)时,再带上 `baseUrl`/`apiKey`/`kind` 让电脑照这个执行;电脑不认识这些字段就按 profileId 办。
     */
    fun metaModel(profile: SyncProfile, model: String, synced: SyncProfile?, reasoningEffort: String? = null): JsonObject = buildJsonObject {
        put("profileId", profile.id)
        put("model", model)
        reasoningEffort?.let { put("reasoningEffort", it) }
        if (synced == null || synced.baseUrl != profile.baseUrl || synced.apiKey != profile.apiKey || synced.kind != profile.kind) {
            put("baseUrl", profile.baseUrl)
            // An implausible key is never sent; the caller sees the omission in metaModelKeyProblem.
            if (ApiKeyValidator.isValidKeyField(profile.apiKey)) put("apiKey", profile.apiKey.trim())
            put("kind", profile.kind)
        }
    }

    /** Non-null when the profile's key would be dropped by [metaModel]; for a log line and a user-visible error. */
    fun metaModelKeyProblem(profile: SyncProfile): String? =
        if (profile.apiKey.isEmpty() || ApiKeyValidator.isValidKeyField(profile.apiKey)) null
        else "API key for ${profile.id} is not plausible; not sent"

    /** 账号主密钥 → 同步密钥(与电脑端 `login::derive_key` 同一公式)。 */
    fun syncKey(masterSecret: ByteArray): ByteArray = deriveKey(masterSecret, "Poem Sync", listOf("models", "v1"))

    /** value = base64(nonce12 || 密文+tag)。解不开、不是协议 JSON 或版本不认识返回 null。 */
    fun decryptPayload(value: String, syncKey: ByteArray): SyncPayload? {
        val bytes = try { decodeBase64(value.trim()) } catch (_: IllegalArgumentException) { return null }
        // 电脑端写入的格式是 `0x00 版本字节 || nonce(12) || 密文+tag`(见 poem-Android 的 crypto::encrypt)。
        // 早期样本没有版本字节(`nonce || 密文+tag`):两种都试,先试带版本字节的,避免把一个恰好以 0 开头的 nonce 当成版本。
        val plain = (if (bytes.isNotEmpty() && bytes[0] == VERSION_BYTE) Aes256Gcm.decrypt(bytes.copyOfRange(1, bytes.size), syncKey) else null)
            ?: Aes256Gcm.decrypt(bytes, syncKey)
            ?: return null
        return try {
            json.decodeFromString(SyncPayload.serializer(), plain.decodeToString()).takeIf { it.v == 1 }
        } catch (_: SerializationException) { null } catch (_: IllegalArgumentException) { null }
    }

    /** 手机只读;这个给测试和将来用。 */
    fun encryptPayload(payload: SyncPayload, syncKey: ByteArray, random: RandomSource = SecureRandomSource): String =
        encodeBase64(Aes256Gcm.encrypt(json.encodeToString(SyncPayload.serializer(), payload).encodeToByteArray(), syncKey, random))

    /** 拉取并解密。404 = [ModelSyncResult.NotSynced];401 等其它错误以 [RelayException] 抛出(调用方处理令牌失效)。 */
    suspend fun fetch(http: RelayHttp, account: RelayAccount): ModelSyncResult {
        val answer = try {
            http.get(account.server, "/v1/kv/$KV_KEY", account.token)
        } catch (e: RelayException) {
            if (e.status == 404) return ModelSyncResult.NotSynced
            throw e
        }
        val value = (answer["value"] as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { it.isString }?.content
            ?: return ModelSyncResult.NotSynced
        val key = syncKey(decodeBase64(account.secret, Base64Variant.Url))
        return decryptPayload(value, key)?.let { ModelSyncResult.Synced(it) } ?: ModelSyncResult.KeyMismatch
    }
}
