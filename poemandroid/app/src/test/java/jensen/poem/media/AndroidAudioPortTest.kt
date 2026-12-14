package jensen.poem.media

import android.content.ContextWrapper
import jensen.poem.core.model.TtsCapabilities
import jensen.poem.core.model.TtsModel
import jensen.poem.core.model.TtsRequest
import jensen.poem.core.model.TtsResponse
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test

class AndroidAudioPortTest {
    @Test fun generationAndSpeakingUseConfiguredVoiceAndSpeedUnlessOverridden() = runTest {
        val requests = mutableListOf<TtsRequest>()
        val response = TtsResponse(byteArrayOf(1, 2), "audio/wav")
        val model = object : TtsModel {
            override val name = "tts"
            override val capabilities = TtsCapabilities()
            override suspend fun synthesize(request: TtsRequest): TtsResponse {
                requests += request
                return response
            }
        }
        val played = mutableListOf<TtsResponse>()
        val port = AndroidAudioPort(ContextWrapper(null), "conversation", model, model.capabilities,
            onSpeak = { played += it }, defaultVoice = "alloy", defaultSpeed = 1.2f)

        port.synthesize(TtsRequest("默认生成"))
        port.speak(TtsRequest("默认朗读"))
        port.synthesize(TtsRequest("指定音色", voice = "nova"))
        port.speak(TtsRequest("指定音色和速度", voice = "nova", speed = 0.8f))

        assertEquals(listOf("alloy", "alloy", "nova", "nova"), requests.map { it.voice })
        assertEquals(listOf(1.2f, 1.2f, 1.2f, 0.8f), requests.map { it.speed })
        assertEquals(listOf(response, response), played)
    }
}
