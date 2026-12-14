package jensen.poem.chat

import jensen.poem.settings.AesGcmKeyCipher
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import javax.crypto.spec.SecretKeySpec
import java.io.File

class PrivateConversationFilesTest {
    @get:Rule val temp = TemporaryFolder()
    private val files = PrivateConversationFiles(AesGcmKeyCipher { SecretKeySpec(ByteArray(32) { 9 }, "AES") })
    @Test fun legacyPlaintextMigratesAndCannotBeSubstitutedBetweenConversations() {
        val old = temp.newFile("a.json"); old.writeText("private-chat-history")
        assertEquals("private-chat-history", files.read(old))
        assertFalse(old.readText().contains("private-chat-history"))
        assertEquals("private-chat-history", files.read(old))
        val other = File(old.parentFile, "b.json"); old.copyTo(other)
        assertThrows(IllegalArgumentException::class.java) { files.read(other) }
        val bytes = old.readBytes(); bytes[bytes.lastIndex] = (bytes.last().toInt() xor 1).toByte(); old.writeBytes(bytes)
        assertThrows(Exception::class.java) { files.read(old) }
    }
}
