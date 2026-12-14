package jensen.poem.settings

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ApiKeyRuleTest {
    @Test fun normalSkKeyIsValid() {
        assertTrue(ApiKeyRule.isValid("sk-proj-AbC123_xyz-987"))
    }

    @Test fun surroundingWhitespaceIsTrimmedBeforeTheCheck() {
        assertTrue(ApiKeyRule.isValid("  sk-abc123  "))
    }

    @Test fun chineseCharacterIsInvalid() {
        assertFalse(ApiKeyRule.isValid("sk-中文密钥abcdef"))
    }

    @Test fun spaceInsideKeyIsInvalid() {
        assertFalse(ApiKeyRule.isValid("sk-abc def123"))
    }

    @Test fun controlCharacterIsInvalid() {
        assertFalse(ApiKeyRule.isValid("sk-abc\ndef123"))
        assertFalse(ApiKeyRule.isValid("sk-abc\tdef123"))
    }

    @Test fun exactly512CharsIsValid() {
        assertTrue(ApiKeyRule.isValid("sk-" + "a".repeat(509)))
    }

    @Test fun over512CharsIsInvalid() {
        assertFalse(ApiKeyRule.isValid("sk-" + "a".repeat(510)))
    }

    @Test fun emptyAndWhitespaceOnlyAreInvalid() {
        assertFalse(ApiKeyRule.isValid(""))
        assertFalse(ApiKeyRule.isValid("   "))
    }

    @Test fun fullWidthCharactersAreInvalid() {
        // U+FF53 U+FF4B is full-width "sk"; looks like ASCII but is not 0x21..0x7E.
        assertFalse(ApiKeyRule.isValid("ｓｋ-abc123"))
    }
}
