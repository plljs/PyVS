package jensen.poem.ui.market

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MarketListHelpersTest {
    @Test fun ratingTextIsHiddenWhenNobodyRated() {
        assertNull(ratingText(0.0, 0))
        assertNull(ratingText(4.5, 0))
        assertNull(ratingText(0.0, 3))
    }

    @Test fun ratingTextShowsOneDecimalAndCount() {
        assertEquals("★ 4.5 (12)", ratingText(4.5, 12))
        assertEquals("★ 5.0 (1)", ratingText(5.0, 1))
        assertEquals("★ 3.7 (30)", ratingText(3.666, 30))
    }

    @Test fun imagesOnlyFromHttpsOrLoopbackHttp() {
        assertTrue(MarketImages.isAllowed("https://market.example.com/api/v1/plugins/a.b/icon?v=1"))
        assertTrue(MarketImages.isAllowed("HTTPS://MARKET.EXAMPLE.COM/x.png"))
        assertTrue(MarketImages.isAllowed("http://127.0.0.1:27197/api/v1/plugins/a.b/icon"))
        assertTrue(MarketImages.isAllowed("http://localhost:3000/i.png"))
        assertTrue(MarketImages.isAllowed("http://10.0.2.2:3000/i.png"))
    }

    @Test fun otherSchemesAndHostsAreRejected() {
        assertFalse(MarketImages.isAllowed(null))
        assertFalse(MarketImages.isAllowed(""))
        assertFalse(MarketImages.isAllowed("/api/v1/plugins/a.b/icon"))
        assertFalse(MarketImages.isAllowed("http://market.example.com/i.png"))
        assertFalse(MarketImages.isAllowed("http://127.0.0.1.evil.com/i.png"))
        // 账号密码写法欺骗：真实主机是 evil.com，不是 127.0.0.1
        assertFalse(MarketImages.isAllowed("http://127.0.0.1@evil.com/i.png"))
        assertFalse(MarketImages.isAllowed("file:///sdcard/a.png"))
        assertFalse(MarketImages.isAllowed("data:image/png;base64,AAAA"))
        assertFalse(MarketImages.isAllowed("javascript:alert(1)"))
    }
}
