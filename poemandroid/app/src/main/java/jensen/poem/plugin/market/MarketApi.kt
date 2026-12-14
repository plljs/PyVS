package jensen.poem.plugin.market

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.ResponseBody
import java.io.File
import java.io.IOException
import java.util.concurrent.TimeUnit

/** 市场调用失败。[code] 是稳定的错误码(界面按它选文案),服务端错误保留服务端的 code。 */
class MarketException(val code: String, message: String, cause: Throwable? = null) : Exception(message, cause)

object MarketErrors {
    const val DISABLED = "disabled"
    const val INVALID_ID = "invalid_id"
    const val INVALID_VERSION = "invalid_version"
    const val INVALID_RESPONSE = "invalid_response"
    const val NETWORK = "network"
    const val RATE_LIMITED = "rate_limited"
    const val NOT_FOUND = "not_found"
    /** 客户端已知该版本被撤回(服务端对撤回版本的下载只回 not_found)。 */
    const val YANKED = "yanked"
    const val TOO_LARGE = "too_large"
    const val REVOKED = "revoked"
    /** 评论、评分、点赞、举报需要先登录 Poem 账号。 */
    const val LOGIN_REQUIRED = "login_required"
    const val VERIFICATION_FAILED = "verification_failed"
    const val SIZE_MISMATCH = "size_mismatch"
    const val INVALID_PACKAGE = "invalid_package"
    const val MANIFEST_MISMATCH = "manifest_mismatch"
    const val INSTALL_FAILED = "install_failed"
    const val INTERNAL = "internal"
}

/** 请求的目标环境:平台、架构、应用版本,以及是否要预发布版。 */
data class MarketTarget(
    val platform: String,
    val arch: String,
    val appVersion: String,
    val includePrerelease: Boolean,
)

/** 列表搜索条件。 */
data class MarketQuery(
    val query: String? = null,
    val type: String? = null,
    val tag: String? = null,
    val sort: String? = null,
    val locale: String? = null,
    val page: Int = 1,
    val pageSize: Int = 20,
)

/**
 * 市场的网络接口。界面与仓库只依赖它,测试里用假实现替换。
 * 所有方法失败时抛 [MarketException]。
 */
interface MarketApi {
    suspend fun list(query: MarketQuery, target: MarketTarget): MarketPluginPage
    suspend fun detail(id: String, target: MarketTarget): MarketPluginDetail
    suspend fun versions(id: String, target: MarketTarget): List<MarketVersion>
    suspend fun downloadMeta(id: String, version: String?, target: MarketTarget): MarketDownloadMeta

    /** 按 [meta] 里的地址把包写到 [dest],返回写入字节数;超过 [maxBytes] 抛 TOO_LARGE。 */
    suspend fun download(meta: MarketDownloadMeta, dest: File, maxBytes: Long): Long
    suspend fun reportInstalled(id: String, report: MarketInstalledReport)
    suspend fun revocations(since: Long): MarketRevocationsData

    /** 评论与评分：读取公开；写入需要账号令牌（[token]），没有令牌时抛 [MarketErrors.LOGIN_REQUIRED]。 */
    suspend fun comments(id: String): List<MarketComment>
    suspend fun ratings(id: String): List<MarketRating>
    suspend fun postRating(id: String, request: MarketRatingRequest, token: String?)
    suspend fun postComment(id: String, content: String, parentId: String?, token: String?)
    suspend fun likeComment(commentId: String, token: String?)
    suspend fun reportComment(commentId: String, reason: String?, token: String?)
}

/**
 * 基于 OkHttp 的实现。超时:连接 10s、读 30s。元数据响应上限 2 MiB。
 * 不跟随重定向,只在包下载时手动跟随;重定向目标必须是 https(本机地址例外)。不自动重试。
 */
class HttpMarketApi(
    private val config: MarketConfig,
    baseClient: OkHttpClient,
) : MarketApi {
    init {
        require(config.enabled) { "market is not configured" }
    }

    private val http: OkHttpClient = baseClient.newBuilder()
        .connectTimeout(CONNECT_TIMEOUT_SECONDS, TimeUnit.SECONDS)
        .readTimeout(READ_TIMEOUT_SECONDS, TimeUnit.SECONDS)
        .followRedirects(false)
        .followSslRedirects(false)
        .build()

    private val collection: HttpUrl = "${config.origin}/api/v1/plugins".toHttpUrl()
    private val rootSlash: HttpUrl = "${config.origin}/api/v1/plugins/".toHttpUrl()

    override suspend fun list(query: MarketQuery, target: MarketTarget): MarketPluginPage {
        val url = collection.newBuilder().apply {
            query.query?.trim()?.takeIf { it.isNotEmpty() }?.let { addQueryParameter("query", it.take(100)) }
            query.type?.let { addQueryParameter("type", it) }
            query.tag?.let { addQueryParameter("tag", it) }
            query.sort?.let { addQueryParameter("sort", it) }
            query.locale?.let { addQueryParameter("locale", it) }
            addQueryParameter("page", query.page.toString())
            addQueryParameter("page_size", query.pageSize.toString())
            withTarget(target)
        }.build()
        return send(Request.Builder().url(url).get().build(), MarketPluginPage.serializer())
    }

    override suspend fun detail(id: String, target: MarketTarget): MarketPluginDetail {
        val url = collection.newBuilder().addPathSegment(id).withTarget(target).build()
        return send(Request.Builder().url(url).get().build(), MarketPluginDetail.serializer())
    }

    override suspend fun versions(id: String, target: MarketTarget): List<MarketVersion> {
        val url = collection.newBuilder().addPathSegment(id).addPathSegment("versions").withTarget(target).build()
        return send(Request.Builder().url(url).get().build(), ListSerializer(MarketVersion.serializer()))
    }

    override suspend fun downloadMeta(id: String, version: String?, target: MarketTarget): MarketDownloadMeta {
        val url = collection.newBuilder().addPathSegment(id).addPathSegment("download").build()
        val body = MarketDownloadRequest(
            version = version,
            platform = target.platform,
            arch = target.arch,
            appVersion = target.appVersion,
            includePrerelease = target.includePrerelease,
        )
        val payload = marketJson.encodeToString(MarketDownloadRequest.serializer(), body)
        val request = Request.Builder().url(url).post(payload.toRequestBody(JSON_TYPE)).build()
        return send(request, MarketDownloadMeta.serializer())
    }

    override suspend fun download(meta: MarketDownloadMeta, dest: File, maxBytes: Long): Long =
        withContext(Dispatchers.IO) {
            try {
                fetchPackage(resolveDownload(meta.downloadUrl), dest, maxBytes)
            } catch (e: IOException) {
                throw MarketException(MarketErrors.NETWORK, e.message ?: "network error", e)
            }
        }

    override suspend fun reportInstalled(id: String, report: MarketInstalledReport) {
        val url = collection.newBuilder().addPathSegment(id).addPathSegment("installed").build()
        val payload = marketJson.encodeToString(MarketInstalledReport.serializer(), report)
        send(Request.Builder().url(url).post(payload.toRequestBody(JSON_TYPE)).build(), MarketAck.serializer())
    }

    private val community: HttpUrl = "${config.origin}/api/v1/poemai/".toHttpUrl()

    private fun authed(builder: Request.Builder, token: String?): Request.Builder {
        if (token.isNullOrBlank()) throw MarketException(MarketErrors.LOGIN_REQUIRED, "login required")
        return builder.header("Authorization", "Bearer $token")
    }

    override suspend fun comments(id: String): List<MarketComment> {
        val url = community.newBuilder().addPathSegment("comments")
            .addQueryParameter("targetType", "plugin").addQueryParameter("targetId", id).build()
        return send(Request.Builder().url(url).get().build(), ListSerializer(MarketComment.serializer()))
    }

    override suspend fun ratings(id: String): List<MarketRating> {
        val url = community.newBuilder().addPathSegment("plugins").addPathSegment(id).addPathSegment("ratings").build()
        return send(Request.Builder().url(url).get().build(), ListSerializer(MarketRating.serializer()))
    }

    override suspend fun postRating(id: String, request: MarketRatingRequest, token: String?) {
        val url = community.newBuilder().addPathSegment("plugins").addPathSegment(id).addPathSegment("ratings").build()
        val json = buildJsonObject {
            put("rating", request.rating)
            request.reviewMd?.takeIf { it.isNotBlank() }?.let { put("review_md", it) }
            request.version?.let { put("version", it) }
        }.toString()
        send(authed(Request.Builder().url(url).post(json.toRequestBody(JSON_TYPE)), token).build(), MarketWriteAck.serializer())
    }

    override suspend fun postComment(id: String, content: String, parentId: String?, token: String?) {
        val url = community.newBuilder().addPathSegment("comments").build()
        val json = buildJsonObject {
            put("targetType", "plugin")
            put("targetId", id)
            put("content", content)
            parentId?.let { put("parent_id", it) }
        }.toString()
        send(authed(Request.Builder().url(url).post(json.toRequestBody(JSON_TYPE)), token).build(), MarketWriteAck.serializer())
    }

    override suspend fun likeComment(commentId: String, token: String?) {
        val url = community.newBuilder().addPathSegment("comments").addPathSegment(commentId).addPathSegment("like").build()
        send(authed(Request.Builder().url(url).post("{}".toRequestBody(JSON_TYPE)), token).build(), MarketWriteAck.serializer())
    }

    override suspend fun reportComment(commentId: String, reason: String?, token: String?) {
        val url = community.newBuilder().addPathSegment("comments").addPathSegment(commentId).addPathSegment("report").build()
        val json = buildJsonObject { reason?.takeIf { it.isNotBlank() }?.let { put("reason", it) } }.toString()
        send(authed(Request.Builder().url(url).post(json.toRequestBody(JSON_TYPE)), token).build(), MarketWriteAck.serializer())
    }

    override suspend fun revocations(since: Long): MarketRevocationsData {
        val url = collection.newBuilder()
            .addPathSegment("revocations")
            .addQueryParameter("since", since.toString())
            .build()
        return send(Request.Builder().url(url).get().build(), MarketRevocationsData.serializer())
    }

    private fun HttpUrl.Builder.withTarget(target: MarketTarget): HttpUrl.Builder = apply {
        addQueryParameter("platform", target.platform)
        addQueryParameter("arch", target.arch)
        addQueryParameter("app_version", target.appVersion)
        addQueryParameter("include_prerelease", target.includePrerelease.toString())
    }

    /** 下载地址只接受 `files/<数字>?expires=..&token=<hex>` 这一种形状,解析后必须仍在同一个源下。 */
    private fun resolveDownload(relative: String): HttpUrl {
        if (!DOWNLOAD_PATH.matches(relative)) throw MarketException(MarketErrors.INVALID_RESPONSE, "download address is malformed")
        val url = rootSlash.resolve(relative)
            ?: throw MarketException(MarketErrors.INVALID_RESPONSE, "download address is malformed")
        if (url.scheme != rootSlash.scheme || url.host != rootSlash.host || url.port != rootSlash.port) {
            throw MarketException(MarketErrors.INVALID_RESPONSE, "download address leaves the market origin")
        }
        return url
    }

    private fun fetchPackage(start: HttpUrl, dest: File, maxBytes: Long): Long {
        var url = start
        for (hop in 0..MAX_REDIRECTS) {
            val next: HttpUrl = http.newCall(Request.Builder().url(url).get().build()).execute().use { resp ->
                if (resp.code in 300..399) {
                    val location = resp.header("Location")
                        ?: throw MarketException(MarketErrors.INVALID_RESPONSE, "redirect without Location")
                    val target = url.resolve(location)
                        ?: throw MarketException(MarketErrors.INVALID_RESPONSE, "malformed redirect")
                    if (!isAllowedRedirect(target)) {
                        throw MarketException(MarketErrors.INVALID_RESPONSE, "refusing redirect to a non-https address")
                    }
                    target
                } else {
                    if (!resp.isSuccessful) {
                        val text = resp.body?.readLimitedText() ?: ""
                        throw parseError(resp.code, text)
                    }
                    val body = resp.body ?: throw MarketException(MarketErrors.INVALID_RESPONSE, "empty package body")
                    if (body.contentLength() > maxBytes) throw MarketException(MarketErrors.TOO_LARGE, "package is too large")
                    return copyPackage(body, dest, maxBytes)
                }
            }
            url = next
        }
        throw MarketException(MarketErrors.INVALID_RESPONSE, "too many redirects")
    }

    private fun copyPackage(body: ResponseBody, dest: File, maxBytes: Long): Long {
        var written = 0L
        body.byteStream().use { input ->
            dest.outputStream().use { out ->
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    written += n
                    if (written > maxBytes) throw MarketException(MarketErrors.TOO_LARGE, "package is too large")
                    out.write(buf, 0, n)
                }
            }
        }
        return written
    }

    private fun isAllowedRedirect(target: HttpUrl): Boolean =
        target.scheme == "https" || (target.scheme == "http" && target.host in MarketConfig.LOCAL_HOSTS)

    private suspend fun <T> send(request: Request, serializer: KSerializer<T>): T = withContext(Dispatchers.IO) {
        try {
            http.newCall(request).execute().use { resp ->
                val body = resp.body ?: throw MarketException(MarketErrors.INVALID_RESPONSE, "empty response")
                val text = body.readLimitedText()
                if (!resp.isSuccessful) throw parseError(resp.code, text)
                val envelope = try {
                    marketJson.decodeFromString(MarketEnvelope.serializer(serializer), text)
                } catch (e: SerializationException) {
                    throw MarketException(MarketErrors.INVALID_RESPONSE, "response is not valid JSON", e)
                } catch (e: IllegalArgumentException) {
                    throw MarketException(MarketErrors.INVALID_RESPONSE, "response is not valid JSON", e)
                }
                if (!envelope.success) throw parseError(resp.code, text)
                envelope.data ?: throw MarketException(MarketErrors.INVALID_RESPONSE, "response has no data")
            }
        } catch (e: IOException) {
            android.util.Log.w("MarketApi", "network failure: ${e::class.java.name}: ${e.message}")
            throw MarketException(MarketErrors.NETWORK, e.message ?: "network error", e)
        }
    }

    /** 读取整个响应体,超过 2 MiB 抛 TOO_LARGE。 */
    private fun ResponseBody.readLimitedText(): String {
        val source = source()
        source.request(META_LIMIT + 1)
        if (source.buffer.size > META_LIMIT) throw MarketException(MarketErrors.TOO_LARGE, "response is too large")
        return source.buffer.readUtf8()
    }

    /** 服务端错误外壳 `{success:false,error:{code,message}}` 解析为 [MarketException];解析不了就按 HTTP 状态码。 */
    private fun parseError(status: Int, text: String): MarketException {
        val error = try {
            marketJson.decodeFromString(MarketEnvelope.serializer(JsonElement.serializer()), text).error
        } catch (e: Exception) {
            null
        }
        return if (error != null && error.code.isNotEmpty()) {
            MarketException(error.code, error.message.ifEmpty { "HTTP $status" })
        } else {
            MarketException("http_$status", "HTTP $status")
        }
    }

    companion object {
        const val CONNECT_TIMEOUT_SECONDS = 10L
        const val READ_TIMEOUT_SECONDS = 30L
        const val META_LIMIT = 2L * 1024 * 1024
        private const val MAX_REDIRECTS = 3
        private val DOWNLOAD_PATH = Regex("^files/[0-9]+\\?expires=[0-9]+&token=[0-9a-f]+$")
        private val JSON_TYPE = "application/json; charset=utf-8".toMediaType()
    }
}
