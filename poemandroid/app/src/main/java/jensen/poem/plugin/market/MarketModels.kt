package jensen.poem.plugin.market

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement

/** 解析市场响应用的 Json:未知字段忽略(向前兼容),null 不写出。 */
internal val marketJson = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
}

/** 服务端统一外壳:成功 `{success:true,data}`,失败 `{success:false,error,request_id}`。 */
@Serializable
data class MarketEnvelope<T>(
    val success: Boolean = false,
    val data: T? = null,
    val error: MarketErrorBody? = null,
    @SerialName("request_id") val requestId: String? = null,
)

@Serializable
data class MarketErrorBody(
    val code: String = "",
    val message: String = "",
    val details: JsonElement? = null,
)

@Serializable
data class MarketPagination(
    val page: Int = 1,
    @SerialName("page_size") val pageSize: Int = 20,
    val total: Long = 0,
    @SerialName("total_pages") val totalPages: Int = 1,
)

@Serializable
data class MarketPluginPage(
    val items: List<MarketPluginSummary> = emptyList(),
    val pagination: MarketPagination = MarketPagination(),
)

@Serializable
data class MarketPublisher(
    val id: String = "",
    val name: String = "",
    val verified: Boolean = false,
    @SerialName("avatar_url") val avatarUrl: String? = null,
)

/** 列表里的一条摘要。 */
@Serializable
data class MarketPluginSummary(
    val id: String = "",
    val slug: String = "",
    val name: String = "",
    val summary: String = "",
    val type: String = "",
    @SerialName("icon_url") val iconUrl: String? = null,
    val publisher: MarketPublisher = MarketPublisher(),
    @SerialName("latest_version") val latestVersion: String = "",
    val downloads: Long = 0,
    val rating: Double = 0.0,
    @SerialName("review_count") val reviewCount: Long = 0,
    val tags: List<String> = emptyList(),
    @SerialName("created_at") val createdAt: String? = null,
    @SerialName("updated_at") val updatedAt: String? = null,
    val featured: Boolean = false,
    val compatible: Boolean = false,
)

/** 详情:摘要字段 + 描述、权限、能力、更新记录等。`extra` 原样保留,客户端暂不解析。 */
@Serializable
data class MarketPluginDetail(
    val id: String = "",
    val slug: String = "",
    val uuid: String? = null,
    val name: String = "",
    val summary: String = "",
    val description: String = "",
    val type: String = "",
    @SerialName("icon_url") val iconUrl: String? = null,
    @SerialName("banner_url") val bannerUrl: String? = null,
    @SerialName("homepage_url") val homepageUrl: String? = null,
    @SerialName("repository_url") val repositoryUrl: String? = null,
    val license: String? = null,
    val publisher: MarketPublisher = MarketPublisher(),
    @SerialName("latest_version") val latestVersion: String = "",
    val downloads: Long = 0,
    val rating: Double = 0.0,
    @SerialName("review_count") val reviewCount: Long = 0,
    @SerialName("rating_distribution") val ratingDistribution: Map<String, Int> = emptyMap(),
    val tags: List<String> = emptyList(),
    @SerialName("created_at") val createdAt: String? = null,
    @SerialName("updated_at") val updatedAt: String? = null,
    val compatibility: MarketCompatibility = MarketCompatibility(),
    val permissions: List<MarketPermission> = emptyList(),
    val capabilities: MarketCapabilities = MarketCapabilities(),
    val changelog: List<MarketChangelogEntry> = emptyList(),
    val extra: JsonElement? = null,
)

@Serializable
data class MarketCompatibility(
    @SerialName("minimum_app_version") val minimumAppVersion: String? = null,
    @SerialName("maximum_app_version") val maximumAppVersion: String? = null,
    val platforms: List<String> = emptyList(),
    val architectures: List<String> = emptyList(),
    val compatible: Boolean = false,
    val reason: String? = null,
)

@Serializable
data class MarketPermission(
    val name: String = "",
    val description: String = "",
    val risk: String = "medium",
    val required: Boolean = true,
)

@Serializable
data class MarketCapabilities(
    val skills: List<String> = emptyList(),
    @SerialName("mcp_servers") val mcpServers: List<String> = emptyList(),
    val tools: List<String> = emptyList(),
    val hooks: List<String> = emptyList(),
)

@Serializable
data class MarketChangelogEntry(
    val version: String = "",
    @SerialName("published_at") val publishedAt: String? = null,
    val content: String = "",
    /** 破坏性更新：不会被“全部更新”静默安装，需要用户确认。 */
    val breaking: Boolean = false,
    val prerelease: Boolean = false,
)

/** `GET /versions` 的一条。签名相关字段都在这里。 */
@Serializable
data class MarketVersion(
    val id: String = "",
    @SerialName("plugin_id") val pluginId: String = "",
    val version: String = "",
    @SerialName("changelog_md") val changelogMd: String = "",
    val breaking: Boolean = false,
    @SerialName("compatibility_min") val compatibilityMin: String? = null,
    @SerialName("compatibility_max") val compatibilityMax: String? = null,
    val platforms: List<String> = emptyList(),
    val architectures: List<String> = emptyList(),
    val prerelease: Boolean = false,
    @SerialName("file_id") val fileId: String = "",
    @SerialName("file_name") val fileName: String = "",
    val size: Long = 0,
    val sha256: String = "",
    val signature: String = "",
    @SerialName("signature_algorithm") val signatureAlgorithm: String = "",
    @SerialName("release_status") val releaseStatus: String = "",
    @SerialName("published_at") val publishedAt: String? = null,
    @SerialName("created_at") val createdAt: String? = null,
)

/** `POST /download` 的请求体。version 为空表示取最新兼容版。 */
@Serializable
data class MarketDownloadRequest(
    val version: String? = null,
    val platform: String,
    val arch: String,
    @SerialName("app_version") val appVersion: String,
    @SerialName("include_prerelease") val includePrerelease: Boolean? = null,
)

/** `POST /download` 的响应:下载元数据,含签名和一个有时效的相对下载地址。 */
@Serializable
data class MarketDownloadMeta(
    @SerialName("plugin_id") val pluginId: String = "",
    val version: String = "",
    @SerialName("file_name") val fileName: String = "",
    @SerialName("download_url") val downloadUrl: String = "",
    @SerialName("expires_at") val expiresAt: String? = null,
    val size: Long = 0,
    val sha256: String = "",
    val signature: String = "",
    @SerialName("signature_algorithm") val signatureAlgorithm: String = "",
    @SerialName("signing_key_id") val signingKeyId: String = "",
    @SerialName("manifest_url") val manifestUrl: String? = null,
)

/** `POST /installed` 的请求体。 */
@Serializable
data class MarketInstalledReport(
    val version: String,
    val platform: String,
    val arch: String,
)

@Serializable
data class MarketAck(val recorded: Boolean = false)

/** 吊销条目。type: key | package | version | source。 */
@Serializable
data class MarketRevocation(
    val type: String = "",
    val target: String = "",
    val reason: String? = null,
    val at: String? = null,
)

@Serializable
data class MarketRevocationsData(
    val serial: Long = 0,
    val items: List<MarketRevocation> = emptyList(),
)

/** 评论作者。 */
@Serializable
data class MarketAuthor(
    val id: String = "",
    val name: String = "",
    @SerialName("avatar_url") val avatarUrl: String? = null,
)

/** 一条评论（含回复）。[rating] 是评分评语附带的星级，纯评论为 null。 */
@Serializable
data class MarketComment(
    val id: String = "",
    val content: String = "",
    @SerialName("review_md") val reviewMd: String = "",
    @SerialName("created_at") val createdAt: String = "",
    @SerialName("display_name") val displayName: String = "",
    val author: MarketAuthor = MarketAuthor(),
    val rating: Int? = null,
    val replies: List<MarketComment> = emptyList(),
) {
    /** 显示用名字：优先 author.name，其次 display_name。 */
    val authorName: String get() = author.name.ifBlank { displayName }

    /** 正文：优先 content，评分评语写在 review_md 里。 */
    val text: String get() = content.ifBlank { reviewMd }
}

/** 一条评分（含评语）。 */
@Serializable
data class MarketRating(
    val id: String = "",
    val rating: Int = 0,
    @SerialName("review_md") val reviewMd: String = "",
    @SerialName("created_at") val createdAt: String = "",
    @SerialName("display_name") val displayName: String = "",
    @SerialName("user_id") val userId: String = "",
)

/** 写入类接口（评分、评论、点赞、举报）的返回体各不相同，客户端只关心“成功了”，其余字段忽略。 */
@Serializable
data class MarketWriteAck(val ok: Boolean = true)

/** 提交评分的参数。[reviewMd] 为空表示只打分不写评语。 */
data class MarketRatingRequest(val rating: Int, val reviewMd: String?, val version: String?)
