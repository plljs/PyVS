package jensen.poem.ui

import org.junit.Assert.*
import org.junit.Test

class UserFacingErrorTest {
    @Test fun removesServerAddressesAndKeepsUsefulReason() {
        val message = UserFacingError.redact("Connection refused at http://43.226.62.254:27197/v1/login and 43.226.62.254:27197")
        assertFalse(message.contains("43.226.62.254"))
        assertFalse(message.contains("27197"))
        assertTrue(message.contains("Connection refused"))
        assertEquals("Invalid verification code", UserFacingError.redact("Invalid verification code"))
    }
    @Test fun removesIpv6AndDomainUrls() {
        val message = UserFacingError.redact("https://relay.example.test/login [2001:db8::1]:8080")
        assertFalse(message.contains("example.test"))
        assertFalse(message.contains("2001:db8"))
    }
}
