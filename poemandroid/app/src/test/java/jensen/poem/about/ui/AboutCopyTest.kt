package jensen.poem.about.ui

import org.junit.Rule
import jensen.poem.i18n.ChineseTexts
import jensen.poem.about.CheckStatus
import jensen.poem.about.ReleaseInfo
import jensen.poem.about.UpdateState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import jensen.poem.about.PoemLinks
import jensen.poem.about.QrImage
import org.junit.Assert.assertNull
import org.junit.Assert.assertFalse

class AboutCopyTest {
    @get:Rule val texts = ChineseTexts()

    private val r020 = ReleaseInfo("0.2.0", "Poem 0.2.0", "- 新", "2026-11-05", "https://example.invalid/poem/releases/v0.2.0", null)
    private val r010 = r020.copy(version = "0.1.0")

    @Test
    fun checkRowStates() {
        assertEquals(AboutCopy.CheckValue(null), AboutCopy.checkValue(UpdateState()))
        assertTrue(AboutCopy.checkValue(UpdateState(status = CheckStatus.Checking)).spinner)
        // 连不上但早先查到过新版:照样提示有新版
        assertTrue(AboutCopy.checkValue(UpdateState(latest = r020, update = r020, status = CheckStatus.Failed)).dot)
    }

    @Test
    fun everyLocaleUsesPoemAuthorAndDescribesRelay() {
        val resources = File("src/main/res").listFiles().orEmpty()
            .map { File(it, "strings_about.xml") }.filter { it.isFile }
        assertTrue("About translations must be inspected", resources.isNotEmpty())
        for (file in resources) {
            val text = file.readText()
            val author = Regex("<string name=\"about_author\">(.*?)</string>").find(text)?.groupValues?.get(1)
            val note = Regex("<string name=\"about_data_note\">(.*?)</string>").find(text)?.groupValues?.get(1)
            assertTrue("${file.path}: Poem author", author?.contains("Jensen") == true)
            assertTrue("${file.path}: network disclosure", note?.contains("Happy Relay") == true)
            assertFalse(file.path, Regex("(?i)wang[ _-]*zan|王赞|王贊").containsMatchIn(author.orEmpty()))
        }
    }

    @Test
    fun unconfiguredContactsAndReleasesHaveNoUpstreamFallback() {
        assertNull(PoemLinks.REPO)
        assertNull(PoemLinks.NEW_ISSUE)
        // 更新检查指向官方服务器(与账号/中继同一个域名)
        assertTrue(PoemLinks.RELEASES_API!!.startsWith("https://www.poemai.top:27197/api/site/updates/latest"))
        assertNull(PoemLinks.X)
        assertNull(QrImage.RES)
        assertFalse(File("src/main/res/drawable-nodpi/wechat_qr.jpg").exists())
    }
}
