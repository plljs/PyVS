package jensen.poem.chat

import jensen.poem.settings.KeyCipher
import java.io.File
import java.io.FileOutputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/** Authenticated records, bound to filename. Old JSON is migrated after a verified write. */
class PrivateConversationFiles(private val cipher: KeyCipher) {
    private val prefix = "POEM-SEALED-1:".toByteArray()
    @Synchronized fun read(file: File): String {
        val bytes = file.readBytes()
        if (!bytes.take(prefix.size).toByteArray().contentEquals(prefix)) {
            val text = bytes.toString(Charsets.UTF_8)
            val modified = file.lastModified()
            write(file, text)
            file.setLastModified(modified)
            return text
        }
        val plain = cipher.decrypt(bytes.copyOfRange(prefix.size, bytes.size)).toString(Charsets.UTF_8)
        val split = plain.indexOf('\n')
        require(split >= 0 && plain.substring(0, split) == file.name) { "Conversation integrity check failed" }
        return plain.substring(split + 1)
    }
    @Synchronized fun write(file: File, text: String) {
        file.parentFile?.mkdirs()
        val plain = (file.name + "\n" + text).toByteArray()
        val sealed = cipher.encrypt(plain)
        check(cipher.decrypt(sealed).contentEquals(plain))
        val tmp = File.createTempFile("sealed-", ".tmp", file.parentFile)
        try {
            FileOutputStream(tmp).use { it.write(prefix); it.write(sealed); it.fd.sync() }
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally { tmp.delete() }
    }
}
