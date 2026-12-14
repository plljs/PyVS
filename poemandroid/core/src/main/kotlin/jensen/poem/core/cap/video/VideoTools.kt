package jensen.poem.core.cap.video

import jensen.poem.core.action.ActionRisk
import jensen.poem.core.action.Risk as ApprovalRisk
import jensen.poem.core.prompt.Prompts
import jensen.poem.core.safety.gate.ConfirmationRequest
import jensen.poem.core.safety.gate.IrrevAction
import jensen.poem.core.tool.AgentTool
import jensen.poem.core.tool.ArgError
import jensen.poem.core.tool.Args
import jensen.poem.core.tool.Concurrency
import jensen.poem.core.tool.Entry
import jensen.poem.core.tool.Risk
import jensen.poem.core.tool.ToolContext
import jensen.poem.core.tool.ToolDef
import jensen.poem.core.tool.ToolExecution
import jensen.poem.core.tool.Verb
import jensen.poem.core.tool.fail
import jensen.poem.core.tool.int
import jensen.poem.core.tool.okObj
import jensen.poem.core.tool.str
import jensen.poem.core.workspace.SandboxPaths
import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.addJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray

internal object VideoFrames : AgentTool {
    override val capability = VIDEO
    override val verb = Verb.VideoFrames
    override val label = "看视频"
    override val risk = Risk.Read
    override val offScreen = true
    override val concurrency = Concurrency.ParallelSafe
    override val entry = Entry.Opens
    override val def = ToolDef("video_frames", Prompts.tool("video_frames"), mapOf(
        "path" to str("Workspace video path, e.g. /workspace/inbox/clip.mp4."),
        "count" to int("Frames to sample evenly, 1-12 (default 6).", 1, 12),
    ), listOf("path"))

    override fun available(ctx: ToolContext) = ctx[VideoCapability.KEY] != null

    override suspend fun execute(a: Args, ctx: ToolContext): ToolExecution {
        val port = ctx[VideoCapability.KEY]?.port ?: return unavailable()
        val path = workspacePath(a.str("path", max = 500)!!)
        val count = a.int("count", 1, 12) ?: 6
        return videoResult {
            val info = port.info(path)
            // 文字模型只返回元数据，不为不会发给模型的图片执行昂贵的解码。
            val frames = if (ctx.config.visionEnabled) port.frames(path, count) else emptyList()
            if (ctx.config.visionEnabled && frames.isEmpty()) {
                return@videoResult fail("video_bad_media", "No frame could be decoded from this video.")
            }
            ToolExecution(okObj {
                put("path", path)
                info.durationMs?.let { put("durationMs", it) }
                put("width", info.width)
                put("height", info.height)
                put("hasAudio", info.hasAudio)
                put("vision", ctx.config.visionEnabled)
                if (!ctx.config.visionEnabled) put("note", "The current model cannot see images; only metadata was read.")
                putJsonArray("frames") {
                    frames.forEach { frame ->
                        addJsonObject { put("atMs", frame.atMs); put("bytes", frame.jpeg.size) }
                    }
                }
            }, images = frames.map { it.jpeg })
        }
    }

    override fun logTarget(o: JsonObject, r: ToolExecution, ctx: ToolContext) = targetPath(o)
}

internal object VideoInfoTool : AgentTool {
    override val capability = VIDEO
    override val verb = Verb.VideoInfo
    override val label = "查看视频信息"
    override val risk = Risk.Read
    override val offScreen = true
    override val concurrency = Concurrency.ParallelSafe
    override val def = ToolDef("video_info", Prompts.tool("video_info"), mapOf(
        "path" to str("Workspace video path, e.g. /workspace/inbox/clip.mp4."),
    ), listOf("path"))

    override fun available(ctx: ToolContext) = ctx[VideoCapability.KEY] != null

    override suspend fun execute(a: Args, ctx: ToolContext): ToolExecution {
        val port = ctx[VideoCapability.KEY]?.port ?: return unavailable()
        val path = workspacePath(a.str("path", max = 500)!!)
        return videoResult {
            val info = port.info(path)
            ToolExecution(okObj {
                put("path", path)
                info.durationMs?.let { put("durationMs", it) }
                put("width", info.width)
                put("height", info.height)
                put("mime", info.mime)
                put("bytes", info.bytes)
                put("hasAudio", info.hasAudio)
            })
        }
    }

    override fun logTarget(o: JsonObject, r: ToolExecution, ctx: ToolContext) = targetPath(o)
}

/** 保存沿用 Poem 的审批策略；每次写入影片库都使用现有确认卡。 */
internal object VideoSave : AgentTool {
    override val capability = VIDEO
    override val verb = Verb.VideoSave
    override val label = "保存视频"
    override val risk = Risk.Write
    override val offScreen = true
    override val logged = true
    override val def = ToolDef("video_save", Prompts.tool("video_save"), mapOf(
        "path" to str("Workspace video path, e.g. /workspace/out/video/clip.mp4."),
        "name" to str("Optional file name, without a path."),
    ), listOf("path"))

    override fun available(ctx: ToolContext) = ctx[VideoCapability.KEY] != null
    override fun approvalRisk(args: JsonObject) = ApprovalRisk(ActionRisk.Change, ask = ConfirmationRequest(
        IrrevAction.other, "", "保存视频到影片库:${
            ((args["name"] as? JsonPrimitive)?.content ?: targetPath(args)?.substringAfterLast('/') ?: "video").take(120)
        }", null, "poem:movies",
    ))

    override suspend fun execute(a: Args, ctx: ToolContext): ToolExecution {
        val port = ctx[VideoCapability.KEY]?.port ?: return unavailable()
        val path = workspacePath(a.str("path", max = 500)!!)
        return videoResult {
            val saved = port.saveToMovies(path, a.str("name", max = 120))
            ToolExecution(okObj {
                put("path", path)
                put("savedAs", saved.savedAs)
                put("uri", saved.uri)
                put("bytes", saved.bytes)
            })
        }
    }

    override fun logTarget(o: JsonObject, r: ToolExecution, ctx: ToolContext) = targetPath(o)
}

private fun targetPath(o: JsonObject): String? = (o["path"] as? JsonPrimitive)?.content
private fun unavailable() = fail("video_unavailable", "Video support is not available.")

private fun workspacePath(value: String): String {
    val prefix = SandboxPaths.WORKSPACE + "/"
    val path = value.trim()
    if (!path.startsWith(prefix) || path.removePrefix(prefix).split('/').any { it.isEmpty() || it == "." || it == ".." } ||
        '\\' in path || '\u0000' in path) {
        throw ArgError("path", "must be a video path under $prefix")
    }
    return path
}

private suspend fun videoResult(block: suspend () -> ToolExecution): ToolExecution = try {
    block()
} catch (e: CancellationException) {
    throw e
} catch (e: VideoError.Unsupported) {
    fail("video_unsupported", e.message ?: "This video is not supported.")
} catch (e: VideoError.TooLarge) {
    fail("video_too_large", "The video is too large; use a shorter clip or compress it first.")
} catch (e: VideoError.BadVideo) {
    fail("video_bad_media", e.message ?: "The file is not a video Poem can decode.")
} catch (e: Exception) {
    fail("video_failed", e.message?.take(300) ?: "Video operation failed.")
}
