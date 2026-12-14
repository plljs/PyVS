package jensen.poem.core.screen.uistate

import jensen.poem.core.assembly.toolDispatcher
import jensen.poem.core.model.Part
import jensen.poem.core.prompt.Feedback
import jensen.poem.core.tool.FakeScreen
import jensen.poem.core.screen.vision.JvmTestImageOps
import jensen.poem.core.screen.vision.VisionService
import jensen.poem.core.screen.vision.says
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** 树不够用、屏上文字也读不到时,读屏结果要说为什么(ocr),提示要指向看图找。 */
class OcrStatusTest {
    private class Screen(
        val ocr: suspend () -> List<VisibleTextLine>?,
        val changing: Boolean = false,
        val unreadableApp: String? = null,
    ) : ScreenPort by FakeScreen() {
        // 一个没名字的节点:App 自己画界面
        override suspend fun snapshot() = ScreenSnapshot("p1", "com.example", emptyList(), 1080, 2400,
            changedDuringRead = changing, unreadableApp = unreadableApp)
        override suspend fun peek() = snapshot()
        override suspend fun readVisibleText() = ocr()
        override suspend fun screenshotPng(): ByteArray = JvmTestImageOps.encode(108, 240) { _, _ -> 128 }
    }

    private fun JsonObject.s(k: String) = this[k]?.jsonPrimitive?.content

    private suspend fun observe(screen: ScreenPort, vision: Boolean = false) =
        toolDispatcher(screen, vision = if (vision) VisionService(says(), JvmTestImageOps) else null)
            .executeRead(Part.ToolCall("o", "phone_observe", "{}")).content

    @Test fun emptyOcrIsReportedWithFindVisuallyAdvice() = runTest {
        val r = observe(Screen({ emptyList() }), vision = true)
        assertEquals("unusable", r.s("treeQuality"))
        assertEquals("empty", r.s("ocr"))
        assertEquals(Feedback.format("tree_poor.no_text.visual", "ocr" to "empty"), r.s("hint"))
        // 没配看图模型时不提看图工具
        val plain = observe(Screen({ emptyList() }))
        assertEquals(Feedback.format("tree_poor.no_text", "ocr" to "empty"), plain.s("hint"))
    }

    @Test fun unreadableWindowStillLeadsToVisualFallback() = runTest {
        val r = observe(Screen({ emptyList() }, unreadableApp = "com.example"), vision = true)
        assertEquals("false", r.s("readable"))
        assertEquals("unusable", r.s("treeQuality"))
        val visual = Feedback.format("tree_poor.no_text.visual", "ocr" to "empty")
        assertEquals(Feedback.format("unreadable_window.fallback", "app" to "com.example", "fallback" to visual), r.s("hint"))
        assertTrue(r.s("hint")!!.contains("do not launch it again"))
        assertFalse(r.s("hint")!!.contains("press back"))
    }

    @Test fun eachReasonForNoTextIsNamed() = runTest {
        assertEquals("unavailable", observe(Screen({ null })).s("ocr"))
        assertEquals("failed", observe(Screen({ throw IllegalStateException("recognizer") })).s("ocr"))
        assertEquals("illegible", observe(Screen({ listOf(VisibleTextLine("・・・", listOf(0, 0, 100, 40))) })).s("ocr"))
        assertEquals("timeout", observe(Screen({ delay(60_000); emptyList() })).s("ocr"))
    }

    @Test fun textIsReadEvenWhenTheTreeChangedDuringTheRead() = runTest {
        val r = observe(Screen({ listOf(VisibleTextLine("明天见", listOf(200, 150, 500, 190))) }, changing = true))
        assertEquals(listOf("明天见"), r["visibleText"]!!.jsonArray.map { (it as JsonObject).s("text") })
        assertFalse("ocr" in r)
        assertTrue(r.s("hint")!!.startsWith(Feedback["tree_poor"]))
    }
}
