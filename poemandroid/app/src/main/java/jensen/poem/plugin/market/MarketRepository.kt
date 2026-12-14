package jensen.poem.plugin.market

import android.content.Context
import android.os.Build
import jensen.poem.BuildConfig
import jensen.poem.core.net.NetProxy
import jensen.poem.plugin.PluginInstallException
import jensen.poem.plugin.PluginInstaller
import jensen.poem.plugin.PluginManifest
import jensen.poem.plugin.PluginRecord
import jensen.poem.plugin.SemVer
import kotlinx.coroutines.CancellationException
import okhttp3.OkHttpClient
import java.io.File
import java.io.IOException
import java.util.UUID
import java.util.zip.ZipFile

/** 本机环境:平台、架构、应用版本。架构由 `Build.SUPPORTED_ABIS[0]` 映射。 */
data class MarketEnvironment(
    val arch: String,
    val appVersion: String,
    val platform: String = PLATFORM,
) {
    companion object {
        const val PLATFORM = "android"

        /** arm64-v8a -> arm64,x86_64 -> x64,其他 -> universal。 */
        fun archFor(abi: String?): String = when (abi) {
            "arm64-v8a" -> "arm64"
            "x86_64" -> "x64"
            else -> "universal"
        }
    }
}

/** 安装的真实阶段,按发生顺序回调给 [MarketRepository.install] 的 onStage。 */
enum class MarketInstallStage { Fetch, Download, Verify, Install }

/** 检查更新的结果。[breaking] 表示主版本号变了。 */
data class UpdateInfo(
    val id: String,
    val installedVersion: String,
    val latestVersion: String,
    val breaking: Boolean = false,
)

/**
 * 市场客户端核心:搜索/详情/版本 -> 下载 -> 签名校验 -> 交给 [installZip] -> 回报安装。
 * 不包含任何界面。失败统一返回 `Result.failure(MarketException)`,[MarketException.code] 供界面选文案。
 */
class MarketRepository(
    private val config: MarketConfig,
    private val environment: MarketEnvironment,
    private val api: MarketApi,
    private val revocations: MarketRevocationStore,
    /** 实际安装:生产环境是 `PluginInstaller(filesDir).installZip(it)`。 */
    private val installZip: (File) -> Result<PluginRecord>,
    /** 下载的临时包放这里,用完即删。 */
    private val downloadDir: File,
    private val trustedKeys: Map<String, String> = OfficialKeys.TRUSTED,
    /** 当前账号的 (服务器地址, 令牌)；未登录返回 null。只在与市场同源时才会作为 Bearer 发出。 */
    private val account: () -> Pair<String, String>? = { null },
) {
    private val target: MarketTarget
        get() = MarketTarget(
            platform = environment.platform,
            arch = environment.arch,
            appVersion = environment.appVersion,
            includePrerelease = config.includePrerelease,
        )

    suspend fun search(query: MarketQuery = MarketQuery()): Result<MarketPluginPage> =
        guard { requireEnabled(); api.list(query, target) }

    suspend fun detail(id: String): Result<MarketPluginDetail> =
        guard { requireEnabled(); requireId(id); api.detail(id, target) }

    suspend fun versions(id: String): Result<List<MarketVersion>> =
        guard { requireEnabled(); requireId(id); api.versions(id, target) }

    /**
     * 把插件 [id] 的 [version](为空则取最新兼容版)装进来。任一步失败都会删除临时包。
     * 成功后若 [MarketConfig.reportInstalls] 为真,尽力回报一次(失败忽略)。
     */
    suspend fun install(
        id: String,
        version: String? = null,
        onStage: ((MarketInstallStage) -> Unit)? = null,
    ): Result<PluginRecord> = guard {
        requireEnabled()
        requireId(id)
        if (version != null && !SemVer.isValid(version)) throw MarketException(MarketErrors.INVALID_VERSION, "version is not semver")

        val state = revocations.load()
        if (config.origin in state.sources) throw MarketException(MarketErrors.REVOKED, "this market source has been revoked")

        onStage?.invoke(MarketInstallStage.Fetch)
        val meta = try {
            api.downloadMeta(id, version, target)
        } catch (e: MarketException) {
            // 服务端对撤回(yanked)版本的下载只回 not_found,这里用本地吊销列表区分
            if (e.code == MarketErrors.NOT_FOUND && version != null && "${id}@${version}" in state.versions) {
                throw MarketException(MarketErrors.YANKED, "this version has been yanked", e)
            }
            throw e
        }
        if (meta.pluginId != id) throw MarketException(MarketErrors.MANIFEST_MISMATCH, "server returned another plugin")
        if (version != null && meta.version != version) throw MarketException(MarketErrors.MANIFEST_MISMATCH, "server returned another version")
        if (!SemVer.isValid(meta.version)) throw MarketException(MarketErrors.INVALID_VERSION, "server version is not semver")
        if (meta.size <= 0 || meta.size > PluginVerifier.MAX_PACKAGE_BYTES) throw MarketException(MarketErrors.TOO_LARGE, "declared package size is out of range")
        if (meta.sha256.lowercase() in state.packages.map { it.lowercase() }) throw MarketException(MarketErrors.REVOKED, "this package has been revoked")
        if ("${id}@${meta.version}" in state.versions) throw MarketException(MarketErrors.REVOKED, "this version has been revoked")

        downloadDir.mkdirs()
        val file = File(downloadDir, "${UUID.randomUUID()}.zip")
        try {
            onStage?.invoke(MarketInstallStage.Download)
            val written = api.download(meta, file, PluginVerifier.MAX_PACKAGE_BYTES)
            if (written != meta.size) throw MarketException(MarketErrors.SIZE_MISMATCH, "downloaded size does not match the declared size")

            onStage?.invoke(MarketInstallStage.Verify)
            PluginVerifier.verify(
                file = file,
                expectedSha256 = meta.sha256,
                signatureBase64 = meta.signature,
                signingKeyId = meta.signingKeyId,
                signatureAlgorithm = meta.signatureAlgorithm,
                trustedKeys = trustedKeys,
                revokedKeyIds = state.keys,
                revokedSha256 = state.packages,
            ).getOrElse { throw verificationError(it) }

            checkManifest(file, id, meta.version)

            onStage?.invoke(MarketInstallStage.Install)
            val record = installZip(file).getOrElse { throw installError(it) }

            if (config.reportInstalls) {
                try {
                    api.reportInstalled(id, MarketInstalledReport(version = record.version, platform = environment.platform, arch = environment.arch))
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // 回报是尽力而为的,失败不影响安装结果
                }
            }
            record
        } finally {
            file.delete()
        }
    }

    /**
     * 对每个已装插件查最新的稳定、兼容当前应用的版本,只返回比已装版本高的。
     * 单个插件查询失败时跳过它(不影响其他插件)。
     */
    suspend fun checkUpdates(installed: List<PluginRecord>): List<UpdateInfo> {
        if (!config.enabled) return emptyList()
        val state = revocations.load()
        val stable = target.copy(includePrerelease = false)
        return installed.mapNotNull { record ->
            val candidates = try {
                api.versions(record.id, stable)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                return@mapNotNull null
            }
            val latest = candidates
                .asSequence()
                .filter { !it.prerelease && SemVer.isValid(it.version) }
                .filter { "${record.id}@${it.version}" !in state.versions }
                .filter { isCompatible(it, environment.appVersion) }
                .maxWithOrNull(Comparator { a, b -> SemVer.compare(a.version, b.version) })
                ?: return@mapNotNull null
            if (SemVer.compare(latest.version, record.version) <= 0) return@mapNotNull null
            UpdateInfo(
                id = record.id,
                installedVersion = record.version,
                latestVersion = latest.version,
                breaking = majorOf(latest.version) != majorOf(record.version),
            )
        }
    }

    /** 拉取吊销列表增量并合并进本地缓存。 */
    // ---------------------------------------------------------------- 评论与评分

    suspend fun comments(id: String): Result<List<MarketComment>> = guard { requireEnabled(); requireId(id); api.comments(id) }

    suspend fun ratings(id: String): Result<List<MarketRating>> = guard { requireEnabled(); requireId(id); api.ratings(id) }

    suspend fun rate(id: String, rating: Int, review: String?, version: String?): Result<Unit> = guard {
        requireEnabled(); requireId(id)
        require(rating in 1..5) { "rating must be 1..5" }
        api.postRating(id, MarketRatingRequest(rating, review?.trim()?.take(REVIEW_MAX), version), tokenForMarket())
    }

    suspend fun comment(id: String, content: String, parentId: String? = null): Result<Unit> = guard {
        requireEnabled(); requireId(id)
        val text = content.trim()
        require(text.isNotEmpty()) { "comment is empty" }
        api.postComment(id, text.take(REVIEW_MAX), parentId, tokenForMarket())
    }

    suspend fun like(commentId: String): Result<Unit> = guard { requireEnabled(); api.likeComment(commentId, tokenForMarket()) }

    suspend fun report(commentId: String, reason: String?): Result<Unit> = guard {
        requireEnabled(); api.reportComment(commentId, reason?.trim()?.take(REASON_MAX), tokenForMarket())
    }

    /** 当前账号是否能用于评论（已登录且账号服务器与市场同源）。界面据此决定显示输入框还是登录提示。 */
    fun canWrite(): Boolean = runCatching { tokenForMarket() }.isSuccess

    /**
     * 账号令牌只发给“就是账号服务器自己”的市场，避免把中继令牌交给任意第三方市场。
     * 未登录或不同源都按“需要登录”处理，不伪造令牌。
     */
    private fun tokenForMarket(): String {
        val (server, token) = account() ?: throw MarketException(MarketErrors.LOGIN_REQUIRED, "login required")
        if (token.isBlank()) throw MarketException(MarketErrors.LOGIN_REQUIRED, "login required")
        val same = runCatching { sameOrigin(server, config.origin) }.getOrDefault(false)
        if (!same) throw MarketException(MarketErrors.LOGIN_REQUIRED, "the market is not served by your account server")
        return token
    }

    suspend fun refreshRevocations(): Result<RevocationState> = guard {
        requireEnabled()
        val current = revocations.load()
        val data = api.revocations(current.serial)
        current.merge(data).also { revocations.save(it) }
    }

    /** 包内 manifest 必须与市场的 id 和版本一致,防止"签名有效但包内是别的插件或版本"。 */
    private fun checkManifest(file: File, id: String, version: String) {
        val text = try {
            ZipFile(file).use { zf ->
                val entry = zf.getEntry(PluginInstaller.MANIFEST)
                    ?: throw MarketException(MarketErrors.INVALID_PACKAGE, "manifest.json missing at the root")
                zf.getInputStream(entry).use { readLimited(it, PluginInstaller.MANIFEST_LIMIT) }
            }
        } catch (e: IOException) {
            throw MarketException(MarketErrors.INVALID_PACKAGE, "package is not a valid zip", e)
        }
        val manifest = try {
            PluginManifest.parse(text)
        } catch (e: Exception) {
            throw MarketException(MarketErrors.INVALID_PACKAGE, "manifest.json is not valid", e)
        }
        if (manifest.id != id) throw MarketException(MarketErrors.MANIFEST_MISMATCH, "package contains another plugin id")
        if (manifest.version != version) throw MarketException(MarketErrors.MANIFEST_MISMATCH, "package contains another version")
    }

    private fun readLimited(input: java.io.InputStream, limit: Int): String {
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            total += n
            if (total > limit) throw MarketException(MarketErrors.INVALID_PACKAGE, "manifest.json is too large")
            out.write(buf, 0, n)
        }
        return out.toString(Charsets.UTF_8.name())
    }

    private fun requireEnabled() {
        if (!config.enabled) throw MarketException(MarketErrors.DISABLED, "market is not configured")
    }

    private fun requireId(id: String) {
        if (!PluginManifest.ID.matches(id)) throw MarketException(MarketErrors.INVALID_ID, "plugin id is malformed")
    }

    private fun verificationError(e: Throwable): MarketException {
        val failure = (e as? PluginVerificationException)?.failure
        val code = failure?.name?.lowercase() ?: MarketErrors.INVALID_PACKAGE
        return MarketException(code, e.message ?: code, e)
    }

    private fun installError(e: Throwable): MarketException = when (e) {
        is PluginInstallException -> MarketException(e.code, e.message ?: e.code, e)
        else -> MarketException(MarketErrors.INTERNAL, e.message ?: "install failed", e)
    }

    /** 把意外异常转成 MarketException;协程取消照常抛出。 */
    private suspend fun <T> guard(block: suspend () -> T): Result<T> = try {
        Result.success(block())
    } catch (e: CancellationException) {
        throw e
    } catch (e: MarketException) {
        Result.failure(e)
    } catch (e: Exception) {
        Result.failure(MarketException(MarketErrors.INTERNAL, e.message ?: "unexpected error", e))
    }

    companion object {
        /** 版本是否兼容 [appVersion]:minimum <= app <= maximum(缺省则不限)。 */
        internal fun isCompatible(version: MarketVersion, appVersion: String): Boolean {
            val min = version.compatibilityMin
            val max = version.compatibilityMax
            if (min != null && SemVer.compare(appVersion, min) < 0) return false
            if (max != null && SemVer.compare(appVersion, max) > 0) return false
            return true
        }

        private fun majorOf(version: String): String = version.substringBefore('.')

        const val REVIEW_MAX = 2000
        const val REASON_MAX = 500

        /** 协议、主机、端口都相同才算同源（默认端口等价）。 */
        internal fun sameOrigin(a: String, b: String): Boolean {
            val x = java.net.URI(a.trim()); val y = java.net.URI(b.trim())
            fun port(u: java.net.URI) = if (u.port != -1) u.port else if (u.scheme.equals("https", true)) 443 else if (u.scheme.equals("http", true)) 80 else -1
            return x.scheme.equals(y.scheme, true) && x.host.equals(y.host, true) && port(x) == port(y)
        }

        /**
         * 生产环境的工厂:用 NetProxy 的 OkHttp、PluginInstaller 装包、下载目录在 cacheDir/market。
         * 吊销缓存写到 `files/plugins/.market-revocations.json`。
         */
        fun create(context: Context, config: MarketConfig, account: () -> Pair<String, String>? = { null }): MarketRepository {
            val environment = MarketEnvironment(
                arch = MarketEnvironment.archFor(Build.SUPPORTED_ABIS.firstOrNull()),
                appVersion = BuildConfig.VERSION_NAME,
            )
            val filesDir = context.filesDir
            val installer = PluginInstaller(filesDir)
            val client: OkHttpClient = NetProxy.shared.client()
            return MarketRepository(
                config = config,
                environment = environment,
                api = HttpMarketApi(config, client),
                revocations = MarketRevocationStore(File(File(filesDir, "plugins"), RevocationState.FILE_NAME)),
                installZip = { installer.installZip(it) },
                downloadDir = File(context.cacheDir, "market"),
                account = account,
            )
        }
    }
}
