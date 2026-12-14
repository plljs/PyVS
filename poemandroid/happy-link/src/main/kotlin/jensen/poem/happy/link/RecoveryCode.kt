package jensen.poem.happy.link

import java.security.MessageDigest

private const val ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"

private fun checksum(master: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(master).copyOf(2)

/**
 * Human-copyable backup of the 32-byte master secret: base32 (RFC 4648, upper case, no padding) of
 * master || first 2 bytes of SHA-256(master), grouped in 4 characters separated by '-'. Local display only.
 */
fun recoveryCode(master: ByteArray): String {
    require(master.size == 32) { "Master secret must be 32 bytes" }
    val data = master + checksum(master)
    val out = StringBuilder()
    var buffer = 0
    var bits = 0
    for (b in data) {
        buffer = (buffer shl 8) or (b.toInt() and 0xFF)
        bits += 8
        while (bits >= 5) { out.append(ALPHABET[(buffer shr (bits - 5)) and 31]); bits -= 5 }
        buffer = buffer and ((1 shl bits) - 1)
    }
    if (bits > 0) out.append(ALPHABET[(buffer shl (5 - bits)) and 31])
    return out.chunked(4).joinToString("-")
}

/** Inverse of [recoveryCode]; tolerant of case, '-' and whitespace. Returns null for any wrong code. */
fun parseRecoveryCode(code: String): ByteArray? {
    val text = code.filterNot { it == '-' || it.isWhitespace() }.uppercase()
    if (text.length != 55) return null // 34 bytes = 272 bits = 55 chars (last char carries 2 zero pad bits)
    val out = ByteArray(34)
    var buffer = 0
    var bits = 0
    var n = 0
    for (ch in text) {
        val v = ALPHABET.indexOf(ch)
        if (v < 0) return null
        buffer = (buffer shl 5) or v
        bits += 5
        if (bits >= 8) {
            if (n >= 34) return null
            out[n++] = ((buffer shr (bits - 8)) and 0xFF).toByte()
            bits -= 8
            buffer = buffer and ((1 shl bits) - 1)
        }
    }
    if (n != 34 || buffer != 0) return null // non-zero leftover pad bits are not canonical
    val master = out.copyOf(32)
    return if (MessageDigest.isEqual(out.copyOfRange(32, 34), checksum(master))) master else null
}
