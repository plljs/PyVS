package jensen.poem.about

import kotlinx.coroutines.test.runTest
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

class ServerReleaseTest {
    private val origin = jensen.poem.BuildConfig.POEM_UPDATE_BASE_URL
    private fun feed(extra: String = "", url: String = "/downloads/test.apk") = """{"schemaVersion":1,"release":{"platform":"android","version":"0.2.0","versionCode":55,"url":"$url","sha256":"${"a".repeat(64)}","size":123,"notes":"更新说明"$extra}}"""

    @Test fun resolvesOwnDownloadAndPreservesIntegrityMetadata() {
        val release = Releases.fromServer(feed(), "$origin/api/site/updates/latest")!!
        assertEquals("$origin/downloads/test.apk", release.apkUrl)
        assertEquals(55L, release.versionCode)
        assertEquals(123L, release.apkSize)
        assertEquals("sha256:${"a".repeat(64)}", release.apkDigest)
        assertEquals(release, Releases.fromJson(Releases.toJson(release)))
    }
    @Test fun emptyFeedIsNotANetworkErrorAndClearsWithdrawnUpdate() = runTest {
        MockWebServer().use { server ->
            server.start()
            val file = Files.createTempDirectory("poem-update").resolve("cache.json").toFile()
            try {
                val checker = UpdateChecker(file, "0.1.0", releaseApi = server.url("/api").toString())
                server.enqueue(MockResponse().setBody(feed(url = "https://example.com/poem.apk")))
                checker.check(true)
                assertTrue(checker.state.value.hasUpdate)
                server.enqueue(MockResponse().setBody("""{"schemaVersion":1,"release":null}"""))
                checker.check(true)
                assertEquals(CheckStatus.Done, checker.state.value.status)
                assertFalse(checker.state.value.hasUpdate)
            } finally { file.parentFile?.deleteRecursively() }
        }
    }
    @Test fun rejectsIncompleteMetadataAndForeignCleartextDownload() {
        for (body in listOf(feed().replace("\"size\":123", "\"size\":0"), feed().replace("\"versionCode\":55", "\"versionCode\":0"),
            feed(url = "http://untrusted.test/poem.apk"), feed().replace("\"${"a".repeat(64)}\"", "\"invalid\""))) {
            assertThrows(IllegalArgumentException::class.java) { Releases.fromServer(body, origin) }
        }
    }
    @Test fun versionCodeMustAlsoIncrease() = runTest {
        MockWebServer().use { server ->
            server.start()
            val file = Files.createTempDirectory("poem-update").resolve("cache.json").toFile()
            try {
                val checker = UpdateChecker(file, "0.1.0", releaseApi = server.url("/api").toString(), currentVersionCode = 60)
                server.enqueue(MockResponse().setBody(feed(url = "https://example.com/poem.apk")))
                checker.check(true)
                assertEquals(CheckStatus.Done, checker.state.value.status)
                assertFalse(checker.state.value.hasUpdate)
            } finally { file.parentFile?.deleteRecursively() }
        }
    }
}
