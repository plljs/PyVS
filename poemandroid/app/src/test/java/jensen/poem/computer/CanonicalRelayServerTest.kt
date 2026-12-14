package jensen.poem.computer

import org.junit.Assert.assertEquals
import org.junit.Test

class CanonicalRelayServerTest {
    @Test fun legacyIpBecomesTheOfficialDomain() {
        assertEquals(OFFICIAL_RELAY_SERVER, canonicalRelayServer("http://43.226.62.254:27197"))
        assertEquals(OFFICIAL_RELAY_SERVER, canonicalRelayServer("http://43.226.62.254:27197/"))
    }

    @Test fun otherServersAreLeftAlone() {
        assertEquals("https://relay.example.com", canonicalRelayServer("https://relay.example.com"))
        assertEquals("http://43.226.62.254:8080", canonicalRelayServer("http://43.226.62.254:8080"))
        assertEquals("http://192.168.1.5:27197", canonicalRelayServer("http://192.168.1.5:27197"))
    }
}
