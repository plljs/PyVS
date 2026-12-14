package jensen.poem.plugin.market

import jensen.poem.happy.crypto.Sodium
import jensen.poem.plugin.PluginInstaller
import jensen.poem.plugin.PluginRecord
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.security.MessageDigest
import java.util.Base64
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class MarketRepositoryTest {
    @get:Rule val tmp = TemporaryFolder()

    private val keys = Sodium.signSeedKeypair(ByteArray(32) { (it * 5 + 2).toByte() })
    private val publicHex = keys.publicKey.toHex()
    private val keyId = sha256(keys.publicKey).toHex()
    private val trusted = mapOf(keyId to publicHex)

    private val pluginId = "com.example.notes"
    private val version = "1.0.0"

    private val environment = MarketEnvironment(arch = "arm64", appVersion = "0.1.43")
    private val config = MarketConfig("https://market.example.com", reportInstalls = true)

    private fun zipBytes(manifestId: String = pluginId, manifestVersion: String = version): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        ZipOutputStream(out).use { z ->
            z.putNextEntry(ZipEntry("manifest.json"))
            z.write(
                """{"schema":1,"id":"$manifestId","name":"笔记","version":"$manifestVersion","kind":"capability",
                    |"skills":[{"name":"notes","path":"skills/notes","display":"笔记"}]}""".trimMargin().toByteArray(),
            )
            z.closeEntry()
            z.putNextEntry(ZipEntry("skills/notes/SKILL.md"))
            z.write("# notes".toByteArray())
            z.closeEntry()
        }
        return out.toByteArray()
    }

    private fun sign(bytes: ByteArray): String = Base64.getEncoder().encodeToString(Sodium.signDetached(bytes, keys.secretKey))

    private fun meta(bytes: ByteArray, signed: ByteArray = bytes, reqVersion: String = version) = MarketDownloadMeta(
        pluginId = pluginId,
        version = reqVersion,
        fileName = "notes.zip",
        downloadUrl = "files/1?expires=9999999999&token=abcd",
        size = bytes.size.toLong(),
        sha256 = sha256(bytes).toHex(),
        signature = sign(signed),
        signatureAlgorithm = "ed25519",
        signingKeyId = keyId,
    )

    private class FakeApi(
        var meta: MarketDownloadMeta,
        var payload: ByteArray,
        val versions: List<MarketVersion> = emptyList(),
    ) : MarketApi {
        var reported = 0
        var reportFails = false
        override suspend fun list(query: MarketQuery, target: MarketTarget) = MarketPluginPage()
        override suspend fun detail(id: String, target: MarketTarget) = MarketPluginDetail(id = id)
        override suspend fun versions(id: String, target: MarketTarget) = versions
        override suspend fun downloadMeta(id: String, version: String?, target: MarketTarget) = meta
        override suspend fun download(meta: MarketDownloadMeta, dest: File, maxBytes: Long): Long {
            dest.writeBytes(payload)
            return payload.size.toLong()
        }
        override suspend fun reportInstalled(id: String, report: MarketInstalledReport) {
            reported++
            if (reportFails) throw MarketException("network", "down")
        }
        override suspend fun revocations(since: Long) = MarketRevocationsData()
        var tokens = mutableListOf<String?>()
        var posted = mutableListOf<String>()
        override suspend fun comments(id: String) = listOf(MarketComment(id = "1", content = "hi"))
        override suspend fun ratings(id: String) = emptyList<MarketRating>()
        override suspend fun postRating(id: String, request: MarketRatingRequest, token: String?) { tokens += token; posted += "rate:${request.rating}:${request.reviewMd}" }
        override suspend fun postComment(id: String, content: String, parentId: String?, token: String?) { tokens += token; posted += "comment:$content:$parentId" }
        override suspend fun likeComment(commentId: String, token: String?) { tokens += token; posted += "like:$commentId" }
        override suspend fun reportComment(commentId: String, reason: String?, token: String?) { tokens += token; posted += "report:$commentId:$reason" }
    }

    private class Harness(val root: File) {
        val filesDir = File(root, "files")
        val downloadDir = File(root, "cache/market")
        val installer = PluginInstaller(filesDir, appVersion = "0.1.43")
        var installCalls = 0
        val installZip: (File) -> Result<PluginRecord> = { file ->
            installCalls++
            installer.installZip(file)
        }
        val revocationStore = MarketRevocationStore(File(File(filesDir, "plugins"), RevocationState.FILE_NAME))
    }

    private fun repo(h: Harness, api: MarketApi, trustedKeys: Map<String, String> = trusted) = MarketRepository(
        config = config,
        environment = environment,
        api = api,
        revocations = h.revocationStore,
        installZip = h.installZip,
        downloadDir = h.downloadDir,
        trustedKeys = trustedKeys,
    )

    private fun leftovers(h: Harness): List<File> = h.downloadDir.listFiles()?.toList().orEmpty()

    @Test fun successInstallsAndReports() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes), bytes)
        val result = repo(h, api).install(pluginId)
        assertTrue(result.exceptionOrNull()?.toString(), result.isSuccess)
        assertEquals(pluginId, result.getOrThrow().id)
        assertEquals(version, result.getOrThrow().version)
        assertEquals(1, h.installCalls)
        assertEquals(1, api.reported)
        assertTrue(leftovers(h).isEmpty())
    }

    @Test fun installedReportCanBeDisabledAndFailureIsIgnored() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes), bytes).apply { reportFails = true }
        val quiet = MarketRepository(
            config = MarketConfig("https://market.example.com", reportInstalls = false),
            environment = environment, api = api, revocations = h.revocationStore,
            installZip = h.installZip, downloadDir = h.downloadDir, trustedKeys = trusted,
        )
        assertTrue(quiet.install(pluginId).isSuccess)
        assertEquals(0, api.reported)

        // 回报失败不影响安装结果
        assertTrue(repo(h, api).install(pluginId).isSuccess)
        assertEquals(1, api.reported)
    }

    @Test fun manifestIdMismatchIsRejected() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes(manifestId = "com.evil.other")
        val api = FakeApi(meta(bytes), bytes)
        val result = repo(h, api).install(pluginId)
        assertEquals(MarketErrors.MANIFEST_MISMATCH, (result.exceptionOrNull() as MarketException).code)
        assertEquals(0, h.installCalls)
        assertTrue(leftovers(h).isEmpty())
    }

    @Test fun manifestVersionMismatchIsRejected() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes(manifestVersion = "9.9.9")
        val api = FakeApi(meta(bytes), bytes)
        val result = repo(h, api).install(pluginId)
        assertEquals(MarketErrors.MANIFEST_MISMATCH, (result.exceptionOrNull() as MarketException).code)
        assertEquals(0, h.installCalls)
        assertTrue(leftovers(h).isEmpty())
    }

    @Test fun serverVersionDifferentFromRequestIsRejected() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes, reqVersion = "2.0.0"), bytes)
        val result = repo(h, api).install(pluginId, version = "1.0.0")
        assertEquals(MarketErrors.MANIFEST_MISMATCH, (result.exceptionOrNull() as MarketException).code)
        assertEquals(0, h.installCalls)
        assertTrue(leftovers(h).isEmpty())
    }

    @Test fun badSignatureDoesNotInstallAndDeletesTemp() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        // 签名对应的是别的字节:验签必然失败
        val api = FakeApi(meta(bytes, signed = "other".toByteArray()), bytes)
        val result = repo(h, api).install(pluginId)
        val error = result.exceptionOrNull() as MarketException
        assertEquals("bad_signature", error.code)
        assertEquals(0, h.installCalls)
        assertEquals(0, api.reported)
        assertTrue(leftovers(h).isEmpty())
    }

    @Test fun unknownSigningKeyIsRejected() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes), bytes)
        val result = repo(h, api, trustedKeys = emptyMap()).install(pluginId)
        assertEquals("unknown_key", (result.exceptionOrNull() as MarketException).code)
        assertEquals(0, h.installCalls)
        assertTrue(leftovers(h).isEmpty())
    }

    @Test fun installReportsStagesInOrder() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val stages = mutableListOf<MarketInstallStage>()
        val result = repo(h, FakeApi(meta(bytes), bytes)).install(pluginId) { stages += it }
        assertTrue(result.isSuccess)
        assertEquals(listOf(MarketInstallStage.Fetch, MarketInstallStage.Download, MarketInstallStage.Verify, MarketInstallStage.Install), stages)
    }

    @Test fun stagesStopAtTheFailingStep() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val stages = mutableListOf<MarketInstallStage>()
        val result = repo(h, FakeApi(meta(bytes, signed = "other".toByteArray()), bytes)).install(pluginId) { stages += it }
        assertTrue(result.isFailure)
        assertEquals(listOf(MarketInstallStage.Fetch, MarketInstallStage.Download, MarketInstallStage.Verify), stages)
    }

    private class NotFoundApi : MarketApi by FakeApi(MarketDownloadMeta(), ByteArray(0)) {
        override suspend fun downloadMeta(id: String, version: String?, target: MarketTarget): MarketDownloadMeta =
            throw MarketException(MarketErrors.NOT_FOUND, "not found")
    }

    @Test fun notFoundForRevokedVersionBecomesYanked() = runBlocking {
        val h = Harness(tmp.root)
        h.revocationStore.save(RevocationState(versions = setOf("$pluginId@$version")))
        val result = repo(h, NotFoundApi()).install(pluginId, version)
        assertEquals(MarketErrors.YANKED, (result.exceptionOrNull() as MarketException).code)
    }

    @Test fun notFoundWithoutRevocationStaysNotFound() = runBlocking {
        val h = Harness(tmp.root)
        val result = repo(h, NotFoundApi()).install(pluginId, version)
        assertEquals(MarketErrors.NOT_FOUND, (result.exceptionOrNull() as MarketException).code)
    }

    @Test fun revokedPackageHashIsRejectedBeforeDownload() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val m = meta(bytes)
        h.revocationStore.save(RevocationState(packages = setOf(m.sha256.uppercase())))
        val stages = mutableListOf<MarketInstallStage>()
        val result = repo(h, FakeApi(m, bytes)).install(pluginId) { stages += it }
        assertEquals(MarketErrors.REVOKED, (result.exceptionOrNull() as MarketException).code)
        assertEquals(listOf(MarketInstallStage.Fetch), stages)
    }

    @Test fun revokedKeyIsRejected() = runBlocking {
        val h = Harness(tmp.root)
        h.revocationStore.save(RevocationState(keys = setOf(keyId)))
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes), bytes)
        val result = repo(h, api).install(pluginId)
        assertEquals(MarketErrors.REVOKED, (result.exceptionOrNull() as MarketException).code)
        assertEquals(0, h.installCalls)
    }

    @Test fun payloadSizeMismatchIsRejected() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes).copy(size = bytes.size + 1L), bytes)
        val result = repo(h, api).install(pluginId)
        assertEquals(MarketErrors.SIZE_MISMATCH, (result.exceptionOrNull() as MarketException).code)
        assertEquals(0, h.installCalls)
        assertTrue(leftovers(h).isEmpty())
    }

    @Test fun checkUpdatesReturnsOnlyCompatibleStableNewer() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes), bytes, versions = listOf(
            candidate("1.1.0"),
            candidate("2.0.0", prerelease = true),
            candidate("3.0.0", minApp = "9.9.9"),
            candidate("1.0.0"),
        ))
        val updates = repo(h, api).checkUpdates(listOf(record(pluginId, "1.0.0")))
        assertEquals(1, updates.size)
        assertEquals("1.1.0", updates[0].latestVersion)
        assertFalse(updates[0].breaking)
    }

    @Test fun checkUpdatesReportsMajorBump() = runBlocking {
        val h = Harness(tmp.root)
        val bytes = zipBytes()
        val api = FakeApi(meta(bytes), bytes, versions = listOf(candidate("2.0.0")))
        val updates = repo(h, api).checkUpdates(listOf(record(pluginId, "1.4.0")))
        assertEquals(1, updates.size)
        assertTrue(updates[0].breaking)
    }

    @Test fun revocationMergeKeepsMaxSerial() {
        val merged = RevocationState(serial = 5, keys = setOf("a")).merge(
            MarketRevocationsData(serial = 3, items = listOf(MarketRevocation(type = "key", target = "b"))),
        )
        assertEquals(5, merged.serial)
        assertEquals(setOf("a", "b"), merged.keys)
    }

    private fun candidate(v: String, prerelease: Boolean = false, minApp: String? = null) = MarketVersion(
        id = v, pluginId = pluginId, version = v, prerelease = prerelease, compatibilityMin = minApp,
    )

    private fun record(id: String, v: String) = PluginRecord(id = id, name = id, version = v)

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it.toInt() and 0xff) }

    private fun sha256(bytes: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(bytes)

    // ---------------------------------------------------------------- 评论与评分

    private fun repoWithAccount(h: Harness, api: MarketApi, account: Pair<String, String>?) = MarketRepository(
        config = config, environment = environment, api = api, revocations = h.revocationStore,
        installZip = h.installZip, downloadDir = h.downloadDir, trustedKeys = trusted, account = { account },
    )

    private fun fakeApi() = FakeApi(meta(ByteArray(1)), ByteArray(1))

    @Test fun commentsAndRatingsAreReadableWithoutLogin() = runBlocking {
        val h = Harness(java.nio.file.Files.createTempDirectory("m").toFile())
        val r = repoWithAccount(h, fakeApi(), null)
        assertEquals("hi", r.comments("com.x.y").getOrThrow().single().text)
        assertTrue(r.ratings("com.x.y").getOrThrow().isEmpty())
        assertFalse(r.canWrite())
    }

    @Test fun writingWithoutLoginIsRefusedAndNothingIsSent() = runBlocking {
        val h = Harness(java.nio.file.Files.createTempDirectory("m").toFile())
        val api = fakeApi()
        val r = repoWithAccount(h, api, null)
        for (result in listOf(r.rate("com.x.y", 5, "great", "1.0.0"), r.comment("com.x.y", "hello"), r.like("1"), r.report("1", "spam"))) {
            assertEquals(MarketErrors.LOGIN_REQUIRED, (result.exceptionOrNull() as MarketException).code)
        }
        assertTrue("没登录时不能发出任何写请求", api.posted.isEmpty())
    }

    @Test fun tokenIsOnlySentToTheSameOriginMarket() = runBlocking {
        val h = Harness(java.nio.file.Files.createTempDirectory("m").toFile())
        val api = fakeApi()
        // 账号服务器与市场不同源：不得把令牌交给市场
        val foreign = repoWithAccount(h, api, "https://account.other.com" to "SECRET")
        assertEquals(MarketErrors.LOGIN_REQUIRED, (foreign.comment("com.x.y", "hi").exceptionOrNull() as MarketException).code)
        assertTrue(api.tokens.isEmpty() && api.posted.isEmpty())
        // 协议不同也不算同源
        assertFalse(repoWithAccount(h, api, "http://market.example.com" to "SECRET").canWrite())
        // 同源（默认端口等价、主机大小写不敏感）：放行并带上令牌
        val same = repoWithAccount(h, api, "https://Market.Example.com:443/" to "SECRET")
        assertTrue(same.canWrite())
        same.comment("com.x.y", "  hello  ", parentId = "7").getOrThrow()
        same.rate("com.x.y", 4, "  ok  ", "1.2.3").getOrThrow()
        same.like("9").getOrThrow()
        same.report("9", "  spam  ").getOrThrow()
        assertEquals(listOf("SECRET", "SECRET", "SECRET", "SECRET"), api.tokens)
        assertEquals(listOf("comment:hello:7", "rate:4:ok", "like:9", "report:9:spam"), api.posted)
    }

    @Test fun inputIsValidatedBeforeAnyRequest() = runBlocking {
        val h = Harness(java.nio.file.Files.createTempDirectory("m").toFile())
        val api = fakeApi()
        val r = repoWithAccount(h, api, "https://market.example.com" to "T")
        assertTrue(r.rate("com.x.y", 0, null, null).isFailure)
        assertTrue(r.rate("com.x.y", 6, null, null).isFailure)
        assertTrue(r.comment("com.x.y", "   ").isFailure)
        assertTrue(r.comment("bad id", "hi").isFailure)
        assertTrue(api.posted.isEmpty())
        r.comment("com.x.y", "x".repeat(5000)).getOrThrow()
        assertEquals(2000, api.posted.single().removePrefix("comment:").removeSuffix(":null").length)
    }

    @Test fun sameOriginRules() {
        assertTrue(MarketRepository.sameOrigin("https://a.com", "https://a.com:443"))
        assertTrue(MarketRepository.sameOrigin("http://a.com", "http://A.com:80/"))
        assertFalse(MarketRepository.sameOrigin("https://a.com", "https://a.com:8443"))
        assertFalse(MarketRepository.sameOrigin("https://a.com", "https://sub.a.com"))
        assertFalse(MarketRepository.sameOrigin("https://a.com", "http://a.com"))
    }
}
