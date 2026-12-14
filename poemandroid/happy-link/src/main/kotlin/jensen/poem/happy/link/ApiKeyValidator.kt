package jensen.poem.happy.link

/**
 * KEY_RULE, shared with the desktop: trimmed, non-empty, at most 512 chars, every char printable ASCII (0x21..0x7E).
 * Invalid keys are hard-rejected: never saved, never sent, never synced.
 */
object ApiKeyValidator {
    const val MAX_LENGTH = 512

    fun isPlausibleApiKey(s: String): Boolean {
        val key = s.trim()
        return key.isNotEmpty() && key.length <= MAX_LENGTH && key.all { it.code in 0x21..0x7E }
    }

    private val POOL_DELIMITER = Regex("[,;\n\r]+")

    /**
     * A stored or pasted key field may hold several keys separated by `,` `;` or newlines (the key pool).
     * Valid only when every non-empty entry is a valid key; one bad entry rejects the whole field.
     */
    fun isValidKeyField(s: String): Boolean {
        val entries = s.split(POOL_DELIMITER).map { it.trim() }.filter { it.isNotEmpty() }
        return entries.isNotEmpty() && entries.all { isPlausibleApiKey(it) }
    }
}
