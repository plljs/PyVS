package jensen.poem.computer

import jensen.poem.happy.link.RelayCache
import jensen.poem.settings.KeyCipher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import java.io.File
import java.security.MessageDigest

/** Files live in noBackupFilesDir. GCM authenticates both identity and cache entry name. */
class EncryptedRelayCache(
    private val root: File, private val cipher: KeyCipher, private val identity: String,
    private val active: () -> Boolean,
) : RelayCache {
    private fun hash(text: String) = MessageDigest.getInstance("SHA-256").digest(text.toByteArray()).joinToString("") { "%02x".format(it) }
    private val directory = File(root, hash(identity))
    private fun path(key: String) = File(directory, hash(key) + ".sealed")

    override suspend fun read(key: String): JsonObject? = withContext(Dispatchers.IO) {
        synchronized(rootLock) {
            if (!active()) return@synchronized null
            val file = path(key)
            if (!file.exists()) return@synchronized null
            try {
                require(file.length() <= MAX_BYTES)
                val envelope = Json.parseToJsonElement(cipher.decrypt(file.readBytes()).toString(Charsets.UTF_8)).jsonObject
                require(envelope["identity"]?.jsonPrimitive?.content == identity && envelope["key"]?.jsonPrimitive?.content == key)
                envelope["value"]?.jsonObject
            } catch (_: Exception) { file.delete(); null }
        }
    }

    override suspend fun write(key: String, value: JsonObject) { withContext(Dispatchers.IO) {
        synchronized(rootLock) {
            if (!active()) return@synchronized
            val plain = buildJsonObject { put("identity", identity); put("key", key); put("value", value) }.toString().toByteArray()
            if (plain.size > MAX_BYTES - 100) { path(key).delete(); return@synchronized }
            directory.mkdirs()
            val target = path(key)
            val temp = File(directory, target.name + ".tmp")
            try {
                java.io.FileOutputStream(temp).use { it.write(cipher.encrypt(plain)); it.fd.sync() }
                if (active()) java.nio.file.Files.move(temp.toPath(), target.toPath(), java.nio.file.StandardCopyOption.REPLACE_EXISTING, java.nio.file.StandardCopyOption.ATOMIC_MOVE)
                // Bound this account's rebuildable cache; never evict the entry just saved.
                val entries = directory.listFiles { f -> f.extension == "sealed" }.orEmpty().sortedBy { it.lastModified() }
                var total = entries.sumOf { it.length() }
                for (entry in entries) {
                    if (total <= MAX_TOTAL_BYTES) break
                    if (entry != target) { val size = entry.length(); if (entry.delete()) total -= size }
                }
            } finally { temp.delete() }
        }
    } }

    override suspend fun remove(key: String) { withContext(Dispatchers.IO) { synchronized(rootLock) { path(key).delete(); Unit } } }
    companion object {
        private val rootLock = Any()
        private const val MAX_BYTES = 32 * 1024 * 1024
        private const val MAX_TOTAL_BYTES = 256L * 1024 * 1024
        fun clear(root: File, identity: String) = synchronized(rootLock) {
            val name = MessageDigest.getInstance("SHA-256").digest(identity.toByteArray()).joinToString("") { "%02x".format(it) }
            File(root, name).deleteRecursively()
            Unit
        }
    }
}
