package jensen.poem.task

import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import jensen.poem.cap.sandbox.AndroidSandbox
import jensen.poem.cap.sandbox.Attachments
import jensen.poem.cap.sandbox.SandboxDirs
import jensen.poem.cap.sandbox.SandboxState
import jensen.poem.chat.SharedFile
import jensen.poem.chat.WorkspaceResolver
import jensen.poem.core.agent.AttachmentLines
import jensen.poem.core.remote.PendingUploads
import jensen.poem.core.remote.RemoteTask
import jensen.poem.core.remote.RemoteTaskError
import jensen.poem.core.remote.RemoteTaskFiles
import jensen.poem.core.remote.TaskFile
import jensen.poem.core.remote.Upload
import jensen.poem.core.workspace.SandboxError
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import java.io.DataInputStream
import java.io.File
import java.io.IOException
import java.util.UUID

internal fun SharedFile.remoteFile() = TaskFile(UUID.nameUUIDFromBytes(uri.toByteArray(Charsets.UTF_8)).toString(), name, size, sha256)

/** Incoming files use the chat inbox gate. Outgoing reads resolve the task's exported MediaStore items only. */
internal class PhoneTaskFiles(private val context: Context, private val exported: (String) -> List<SharedFile>) : RemoteTaskFiles {
    override val uploads by lazy { PendingUploads(File(context.cacheDir, "remote-uploads"), Attachments.MIN_FREE) }

    override fun start(conversation: String, goal: String, files: List<Upload>, launch: (String) -> RemoteTask): RemoteTask {
        val dirs = SandboxDirs(context)
        val sandbox = AndroidSandbox(context, SandboxState.get(context))
        val key = WorkspaceResolver.resolveFor(context, conversation)
        val bytes = files.sumOf { it.size }
        // 电脑传输不在存储档位范围内:电脑端 RemoteTaskFiles 也是固定 200 MB,这里保持同一定额
        if (sandbox.freeBytes() - bytes < Attachments.MIN_FREE || sandbox.workspaceBytes(key) + bytes > Attachments.WORKSPACE_MAX)
            throw IOException("Not enough space for attachments")
        return runBlocking(Dispatchers.IO) {
            try {
                Attachments.withTaskFiles(files.map { it.name to it.path }, dirs.workspace(key), dirs.gate, dirs.tree,
                    { sandbox.freeBytes() >= Attachments.MIN_FREE && sandbox.workspaceBytes(key) <= Attachments.WORKSPACE_MAX }) { stored ->
                    launch(AttachmentLines.composeBytes(goal, stored))
                }
            } catch (e: SandboxError) { throw IOException("Cannot import into this workspace", e) }
        }
    }

    override fun read(taskId: String, file: TaskFile, offset: Long): ByteArray {
        val item = exported(taskId).firstOrNull { it.remoteFile().id == file.id }
            ?: throw RemoteTaskError.General(RemoteTaskError.Code.NOT_FOUND, "No such result file")
        val descriptor = try { context.contentResolver.openFileDescriptor(Uri.parse(item.uri), "r") }
            catch (e: SecurityException) { throw IOException("Export is no longer readable", e) }
        descriptor ?: throw IOException("Export is unavailable")
        ParcelFileDescriptor.AutoCloseInputStream(descriptor).use { input ->
            if (input.channel.size() != file.size) throw IOException("Export size changed")
            input.channel.position(offset)
            return ByteArray(minOf(file.size - offset, PendingUploads.CHUNK_BYTES.toLong()).toInt()).also {
                DataInputStream(input).readFully(it)
            }
        }
    }
}
