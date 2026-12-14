package jensen.poem.plugin.market

import org.junit.Assert.assertEquals
import org.junit.Test
import java.security.MessageDigest

class OfficialKeysTest {
    @Test fun keyIdIsSha256OfPublicKeyBytes() {
        for ((keyId, publicHex) in OfficialKeys.TRUSTED) {
            val publicKey = ByteArray(publicHex.length / 2) { publicHex.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
            assertEquals(32, publicKey.size)
            val digest = MessageDigest.getInstance("SHA-256").digest(publicKey)
            assertEquals(keyId, digest.joinToString("") { "%02x".format(it.toInt() and 0xff) })
        }
    }
}
