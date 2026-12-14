package jensen.poem.computer

import jensen.poem.settings.AesGcmKeyCipher
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import javax.crypto.spec.SecretKeySpec

class EncryptedRelayCacheTest {
    @get:Rule val temp = TemporaryFolder()
    private val cipher = AesGcmKeyCipher { SecretKeySpec(ByteArray(32) { 7 }, "AES") }
    private val value = buildJsonObject { put("message", "private-chat-content"); put("avatar", "private-image") }
    @Test fun roundTripNeverWritesPlaintextAndRejectsTampering() = runTest {
        val root = temp.newFolder(); val cache = EncryptedRelayCache(root, cipher, "server/account/key") { true }
        cache.write("history:1", value)
        val file = root.walkTopDown().first { it.isFile }
        assertFalse(file.readBytes().toString(Charsets.ISO_8859_1).contains("private-chat-content"))
        assertEquals(value, cache.read("history:1"))
        val bytes = file.readBytes(); bytes[bytes.lastIndex] = (bytes.last().toInt() xor 1).toByte(); file.writeBytes(bytes)
        assertNull(cache.read("history:1"))
        assertFalse(file.exists())
    }
    @Test fun isolatesAccountsKeysAndRejectsLateWritesAfterLogout() = runTest {
        val root = temp.newFolder(); var active = true
        val cache = EncryptedRelayCache(root, cipher, "server/alice/key1") { active }
        cache.write("history:1", value)
        assertNull(EncryptedRelayCache(root, cipher, "server/bob/key1") { true }.read("history:1"))
        assertNull(EncryptedRelayCache(root, cipher, "server/alice/key2") { true }.read("history:1"))
        active = false
        EncryptedRelayCache.clear(root, "server/alice/key1")
        cache.write("history:1", value)
        assertFalse(root.walkTopDown().any { it.isFile })
    }
    @Test fun wrongDeviceKeyCannotReadCache() = runTest {
        val root = temp.newFolder()
        EncryptedRelayCache(root, cipher, "alice") { true }.write("profile", value)
        val wrong = AesGcmKeyCipher { SecretKeySpec(ByteArray(32) { 8 }, "AES") }
        assertNull(EncryptedRelayCache(root, wrong, "alice") { true }.read("profile"))
    }
}
