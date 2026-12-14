package jensen.poem.voice

import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test

class WakeWordSettingsDeviceTest {
    @Test fun customChinesePhrasesUseTokensFromTheBundledModel() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        for (phrase in listOf("小诗小诗", "你好助手", "你好小爱", WakeWordSettings.DEFAULT_PHRASE)) {
            assertNotNull(phrase, WakeWordSettings.keyword(context, phrase))
        }
        assertNull(WakeWordSettings.keyword(context, "a"))
        assertNull(WakeWordSettings.keyword(context, "@custom"))
    }

    @Test fun phraseAndWaitingBubbleSurviveReopeningSettings() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val before = WakeWordSettings(context)
        val phrase = before.phrase
        val waiting = before.showWaiting
        try {
            before.phrase = "你好助手"
            before.showWaiting = false
            val reopened = WakeWordSettings(context)
            assertEquals("你好助手", reopened.phrase)
            assertFalse(reopened.showWaiting)
        } finally {
            before.phrase = phrase
            before.showWaiting = waiting
        }
    }
}
