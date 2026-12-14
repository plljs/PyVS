package jensen.poem.happy.link

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ApiKeyValidatorTest {
    @Test fun normalSkKeyIsAccepted() {
        assertTrue(ApiKeyValidator.isPlausibleApiKey("sk-proj-AbC123_xyz-987"))
    }

    @Test fun keyOf512CharsIsAccepted() {
        assertTrue(ApiKeyValidator.isPlausibleApiKey("sk-" + "a".repeat(509)))
    }

    @Test fun keyOver512CharsIsRejected() {
        assertFalse(ApiKeyValidator.isPlausibleApiKey("sk-" + "a".repeat(510)))
    }

    @Test fun fullWidthCharactersAreRejected() {
        assertFalse(ApiKeyValidator.isPlausibleApiKey("ｓｋ-abc123"))
    }

    @Test fun chineseTextIsRejected() {
        assertFalse(ApiKeyValidator.isPlausibleApiKey("sk-中文密钥abcdef"))
    }

    @Test fun keyWithSpaceIsRejected() {
        assertFalse(ApiKeyValidator.isPlausibleApiKey("sk-abc def123"))
    }

    @Test fun emptyKeyIsRejected() {
        assertFalse(ApiKeyValidator.isPlausibleApiKey(""))
        assertFalse(ApiKeyValidator.isPlausibleApiKey("   "))
    }
}
