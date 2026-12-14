package jensen.poem.plugin.market

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class MarketConfigTest {
    @Test fun emptyMeansDisabled() {
        val config = MarketConfig(baseUrl = "  ")
        assertFalse(config.enabled)
        assertEquals("", config.origin)
    }

    @Test fun httpsIsNormalizedWithoutTrailingSlash() {
        assertEquals("https://market.example.com", MarketConfig("https://Market.Example.com/").origin)
        assertEquals("https://market.example.com:8443/base", MarketConfig("https://market.example.com:8443/base/").origin)
        assertTrue(MarketConfig("https://market.example.com").enabled)
    }

    @Test fun localHostsMayUseHttp() {
        assertEquals("http://localhost:8080", MarketConfig("http://localhost:8080/").origin)
        assertEquals("http://127.0.0.1", MarketConfig("http://127.0.0.1").origin)
        assertEquals("http://10.0.2.2:27197", MarketConfig("http://10.0.2.2:27197").origin)
    }

    @Test fun remoteHttpIsRejected() {
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("http://market.example.com") }
    }

    @Test fun otherSchemesAreRejected() {
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("ftp://market.example.com") }
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("market.example.com") }
    }

    @Test fun userInfoIsRejected() {
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("https://user:pw@market.example.com") }
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("https://user@market.example.com") }
    }

    @Test fun queryAndFragmentAreRejected() {
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("https://market.example.com/?x=1") }
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("https://market.example.com/#frag") }
    }

    @Test fun whitespaceInsideIsRejected() {
        assertThrows(IllegalArgumentException::class.java) { MarketConfig("https://market example.com") }
    }
}
