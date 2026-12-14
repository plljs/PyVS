package jensen.poem.voice.model

import jensen.poem.voice.model.adapters.AndroidSystemSttAdapter
import jensen.poem.voice.model.adapters.AndroidSystemTtsAdapter
import jensen.poem.voice.model.adapters.BailianSttAdapter
import jensen.poem.voice.model.adapters.DoubaoSttAdapter
import jensen.poem.voice.model.adapters.FunAsrSttAdapter
import jensen.poem.voice.model.adapters.GeminiTtsAdapter
import jensen.poem.voice.model.adapters.OpenAiRealtimeAdapter
import jensen.poem.voice.model.adapters.OpenAiSpeechTtsAdapter
import jensen.poem.voice.model.adapters.ProviderSttAdapter
import jensen.poem.voice.model.adapters.RealtimeAdapter
import jensen.poem.voice.model.adapters.SttAdapter
import jensen.poem.voice.model.adapters.TtsAdapter
import jensen.poem.voice.model.adapters.VendorSttAdapter
import jensen.poem.voice.model.adapters.VendorTtsAdapter
import jensen.poem.voice.model.adapters.VolcDuplexRealtimeAdapter

class VoiceAdapterRegistry(
    sttAdapters: List<SttAdapter> = listOf(
        AndroidSystemSttAdapter(),
        ProviderSttAdapter(SttProtocol.AudioTranscriptions),
        ProviderSttAdapter(SttProtocol.ChatInputAudio),
        ProviderSttAdapter(SttProtocol.GeminiInline),
        DoubaoSttAdapter(),
        FunAsrSttAdapter(),
        BailianSttAdapter(),
    ) + VendorSttAdapter.PROTOCOLS.map(::VendorSttAdapter),
    ttsAdapters: List<TtsAdapter> = listOf(
        OpenAiSpeechTtsAdapter(),
        GeminiTtsAdapter(),
        AndroidSystemTtsAdapter(),
    ) + VendorTtsAdapter.PROTOCOLS.map(::VendorTtsAdapter),
    realtimeAdapters: List<RealtimeAdapter> = listOf(
        VolcDuplexRealtimeAdapter(),
        OpenAiRealtimeAdapter(),
    ),
) {
    private val stt = sttAdapters.associateBy { it.protocol }
    private val tts = ttsAdapters.associateBy { it.protocol }
    private val realtime = realtimeAdapters.associateBy { it.protocol }

    fun stt(model: ResolvedVoiceModel): SttAdapter {
        val binding = model.model.stt ?: throw VoiceModelError.Unsupported(VoiceCapability.STT)
        return stt[binding.protocol] ?: throw VoiceModelError.Unsupported(VoiceCapability.STT, binding.protocol.name)
    }

    fun tts(model: ResolvedVoiceModel): TtsAdapter {
        val binding = model.model.tts ?: throw VoiceModelError.Unsupported(VoiceCapability.TTS)
        return tts[binding.protocol] ?: throw VoiceModelError.Unsupported(VoiceCapability.TTS, binding.protocol.name)
    }

    fun realtime(model: ResolvedVoiceModel): RealtimeAdapter {
        val binding = model.model.realtime ?: throw VoiceModelError.Unsupported(VoiceCapability.REALTIME)
        return realtime[binding.protocol]
            ?: throw VoiceModelError.Unsupported(VoiceCapability.REALTIME, binding.protocol.name)
    }
}
