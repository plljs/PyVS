package jensen.poem.happy.link

import jensen.poem.happy.crypto.PayloadCipher
import jensen.poem.happy.crypto.decodeBase64
import jensen.poem.happy.crypto.encodeBase64
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** 一个待上传的附件(字节已在内存里)。 */
class OutgoingAttachment(val name: String, val mime: String, val bytes: ByteArray)

/** 消息体里 `content.attachments` 的一项:只有引用,没有字节。 */
data class AttachmentRef(val id: String, val name: String, val mime: String, val size: Int) {
    fun toJson(): JsonObject = buildJsonObject { put("id", id); put("name", name); put("mime", mime); put("size", size) }
}

class AttachmentTooLarge(val name: String, val size: Int) : Exception("\"$name\" is too large (max ${AttachmentUploader.MAX_BYTES / 1024 / 1024} MB)")

/**
 * 把附件端到端加密后经中继 KV(`POST /v1/kv`)传给电脑。格式(电脑端 attachments.rs 同款):
 * - 字节按 [CHUNK_BYTES] 分块;每块 base64 成字符串,作为 JSON 字符串值用会话数据密钥加密,再 base64,存 `att:<id>:<序号>`。
 * - 最后写清单 `att:<id>:meta` = 加密的 `{name,mime,size,chunks}`(清单最后写,电脑看到清单就表示块都齐了)。
 * 每个请求只带一块(服务器的请求体限制按 1MB 算,一块加密后约 470KB)。新 key 的 version 是 -1。
 */
class AttachmentUploader(
    private val http: RelayHttp,
    private val account: RelayAccount,
    private val cipher: PayloadCipher,
    private val newId: () -> String = ConversationApi::clientId,
) {
    /** 超限的(任何一个)直接抛 [AttachmentTooLarge],不会上传任何东西。 */
    suspend fun upload(items: List<OutgoingAttachment>): List<AttachmentRef> {
        items.firstOrNull { it.bytes.size > MAX_BYTES }?.let { throw AttachmentTooLarge(it.name, it.bytes.size) }
        if (items.size > MAX_COUNT) throw RelayException("At most $MAX_COUNT attachments per message")
        return items.map { upload(it) }
    }

    private suspend fun upload(item: OutgoingAttachment): AttachmentRef {
        val id = newId().filter { it.isLetterOrDigit() || it == '-' || it == '_' }.take(64).ifEmpty { throw RelayException("Bad attachment id") }
        val parts = chunks(item.bytes)
        parts.forEachIndexed { i, part -> put("att:$id:$i", cipher.encryptToBase64(JsonPrimitive(encodeBase64(part)))) }
        put("att:$id:meta", cipher.encryptToBase64(buildJsonObject {
            put("name", item.name); put("mime", item.mime); put("size", item.bytes.size); put("chunks", parts.size)
        }))
        return AttachmentRef(id, item.name, item.mime, item.bytes.size)
    }

    private suspend fun put(key: String, value: String) {
        http.post(account.server, "/v1/kv", account.token, buildJsonObject {
            put("mutations", buildJsonArray {
                add(buildJsonObject { put("key", key); put("value", value); put("version", -1) })
            })
        })
    }

    companion object {
        const val MAX_BYTES = 8 * 1024 * 1024
        const val MAX_COUNT = 8
        const val CHUNK_BYTES = 256 * 1024

        fun chunks(bytes: ByteArray): List<ByteArray> =
            if (bytes.isEmpty()) emptyList() else (0 until bytes.size step CHUNK_BYTES).map { bytes.copyOfRange(it, minOf(it + CHUNK_BYTES, bytes.size)) }

        fun refsJson(refs: List<AttachmentRef>): JsonArray = JsonArray(refs.map { it.toJson() })

        /** 取回方向(测试和以后的电脑->手机用):按清单把块拼回字节。 */
        fun assemble(cipher: PayloadCipher, meta: String, chunk: (Int) -> String?): ByteArray? {
            val m = cipher.decryptFromBase64(meta) as? JsonObject ?: return null
            val n = (m["chunks"] as? JsonPrimitive)?.content?.toIntOrNull() ?: return null
            val out = java.io.ByteArrayOutputStream()
            for (i in 0 until n) {
                val sealed = chunk(i) ?: return null
                val text = (cipher.decryptFromBase64(sealed) as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
                out.write(decodeBase64(text))
            }
            return out.toByteArray()
        }
    }
}
