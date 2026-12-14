package jensen.poem.core.cap.transcribe

import jensen.poem.core.tool.AgentTool

internal object TranscribeGroup {
    val tools: List<AgentTool> = listOf(AudioTranscribe)
}
