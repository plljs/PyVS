package jensen.poem.core.storage

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.FileSystemException
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/** Publish a complete private-state snapshot while preserving the last version on failure. */
object AtomicFiles {
    /**
     * Stage a private-state snapshot beside its target, then publish it with [replace].
     * Callers create the parent directory and publish their in-memory state only after this returns.
     * Each writer owns its temporary file; failures never fall back to truncating the target.
     * [durable] syncs the staged contents, but does not promise directory-entry crash durability.
     */
    fun write(target: File, bytes: ByteArray, durable: Boolean = true) {
        val parent = target.absoluteFile.parentFile ?: throw IOException("State file has no parent")
        val staged = File.createTempFile(".poem-state-", ".tmp", parent)
        try {
            FileOutputStream(staged).use { out ->
                out.write(bytes)
                if (durable) out.fd.sync()
            }
            replace(staged, target)
        } finally {
            staged.delete()
        }
    }

    fun write(target: File, text: String, durable: Boolean = true) =
        write(target, text.toByteArray(Charsets.UTF_8), durable)

    fun replace(source: File, target: File) {
        for (attempt in 0..7) {
            try {
                move(source, target)
                return
            } catch (e: FileSystemException) {
                // Windows readers can briefly deny replacement. Retry the move, never delete the target.
                if (attempt == 7 || !source.exists()) throw e
                try { Thread.sleep(10L * (attempt + 1)) } catch (interrupted: InterruptedException) {
                    Thread.currentThread().interrupt()
                    throw IOException("Interrupted while replacing app state", interrupted)
                }
            }
        }
    }

    private fun move(source: File, target: File) {
        try {
            Files.move(source.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } catch (_: AtomicMoveNotSupportedException) {
            Files.move(source.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
        }
    }
}
