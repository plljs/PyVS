package jensen.poem.voice

import org.junit.Assert.assertEquals
import org.junit.Test

class CustomWakeCommandTest {
    @Test fun stripsCustomPhraseWithAsrPunctuationAndRepetitions() {
        assertEquals("打开微信", commandAfterWake("小诗，小诗！小诗小诗，打开微信", "小诗小诗"))
        assertEquals("", commandAfterWake("你好，助手！", "你好助手"))
        assertEquals("请联系小诗小诗", commandAfterWake("请联系小诗小诗", "小诗小诗"))
    }
}
