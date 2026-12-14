package jensen.poem.settings

import jensen.poem.happy.link.ApiKeyValidator

/**
 * KEY_RULE (same as the desktop): after trimming, non-empty, at most 512 characters, every character
 * printable ASCII 0x21..0x7E. Spaces, control characters, non-ASCII (Chinese, full-width, emoji) are invalid.
 * Single source of truth is [ApiKeyValidator] in happy-link; this is the app-facing name.
 */
object ApiKeyRule {
    fun isValid(s: String): Boolean = ApiKeyValidator.isPlausibleApiKey(s)

    /** A key field that may hold a comma/semicolon/newline separated pool: every entry must be valid. */
    fun isValidField(s: String): Boolean = ApiKeyValidator.isValidKeyField(s)
}
