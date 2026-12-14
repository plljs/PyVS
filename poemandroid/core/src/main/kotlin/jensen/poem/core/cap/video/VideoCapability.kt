package jensen.poem.core.cap.video

import jensen.poem.core.capability.Capability
import jensen.poem.core.capability.CapabilityKey
import jensen.poem.core.capability.CapabilityStatus
import jensen.poem.core.capability.PromptEnv
import jensen.poem.core.prompt.Prompts
import jensen.poem.core.tool.AgentTool
import jensen.poem.core.tool.ToolContext

const val VIDEO = "video"

internal class VideoCapability(val port: VideoPort) : Capability {
    override val id = VIDEO
    override val folds = true
    override fun status(): CapabilityStatus = CapabilityStatus.Available
    override fun tools(): List<AgentTool> = VideoGroup.tools
    override fun sections(env: PromptEnv): List<String> =
        if (env.isOpen(id) && tools().any { it.name in env.offered })
            listOf(env.gate(Prompts.capability(VIDEO))) else emptyList()

    override fun onTaskStart(ctx: ToolContext) { ctx[KEY] = this }

    companion object { val KEY = CapabilityKey<VideoCapability>(VIDEO) }
}

internal object VideoGroup {
    val tools: List<AgentTool> = listOf(VideoFrames, VideoInfoTool, VideoSave)
}
