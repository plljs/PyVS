package jensen.poem.storage

import java.io.File

/** Replace private app state without a delete-then-write window on either Android or Windows. */
object AtomicFiles {
    fun replace(source: File, target: File) = jensen.poem.core.storage.AtomicFiles.replace(source, target)

    fun write(target: File, bytes: ByteArray, durable: Boolean = true) =
        jensen.poem.core.storage.AtomicFiles.write(target, bytes, durable)

    fun write(target: File, text: String, durable: Boolean = true) =
        jensen.poem.core.storage.AtomicFiles.write(target, text, durable)
}
