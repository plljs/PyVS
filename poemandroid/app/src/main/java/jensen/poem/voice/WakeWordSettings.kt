package jensen.poem.voice

import android.content.Context
import android.icu.text.Transliterator
import jensen.poem.identity.PoemIdentity
import java.text.Normalizer

class WakeWordSettings(context: Context) {
    private val prefs = PoemIdentity.preferences(context, "voice_wake_options")
    var phrase: String
        get() = prefs.getString("phrase", DEFAULT_PHRASE) ?: DEFAULT_PHRASE
        set(value) { prefs.edit().putString("phrase", value.trim()).apply() }
    var showWaiting: Boolean
        get() = prefs.getBoolean("show_waiting", true)
        set(value) { prefs.edit().putBoolean("show_waiting", value).apply() }

    /** Screen off releases the microphone and stops decoding until the screen turns on again. */
    var pauseWhenScreenOff: Boolean
        get() = prefs.getBoolean("pause_screen_off", false)
        set(value) { prefs.edit().putBoolean("pause_screen_off", value).apply() }

    /** Audio chunk length in ms (fast 100, medium 200, slow 300): longer chunks wake the CPU less often. */
    var chunkMs: Int
        get() = prefs.getInt("chunk_ms", SPEEDS[0]).takeIf { it in SPEEDS } ?: SPEEDS[0]
        set(value) { prefs.edit().putInt("chunk_ms", if (value in SPEEDS) value else SPEEDS[0]).apply() }

    companion object {
        const val DEFAULT_PHRASE = "你好珀姆"
        val SPEEDS = listOf(100, 200, 300)

        /** The bundled bilingual model uses tone-marked pinyin initials/finals for Chinese. */
        fun keyword(context: Context, phrase: String): String? {
            val clean = phrase.trim()
            if (clean.length !in 2..12 || !clean.all { it in '\u4e00'..'\u9fff' }) return null
            if (clean == DEFAULT_PHRASE) return "n ǐ h ǎo p ò m ǔ :3.0 #0.10 @你好珀姆"
            val tokens = context.assets.open("wake/tokens.txt").bufferedReader().useLines { lines ->
                lines.map { it.substringBefore(' ') }.toSet()
            }
            val latin = Normalizer.normalize(Transliterator.getInstance("Han-Latin").transliterate(clean), Normalizer.Form.NFC)
            val pieces = latin.lowercase().split(Regex("[\\s'’]+"))
            val initials = listOf("zh", "ch", "sh", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "j", "q", "x", "r", "z", "c", "s")
            val result = mutableListOf<String>()
            for (syllable in pieces) {
                if (syllable.isEmpty()) continue
                val initial = initials.firstOrNull { syllable.startsWith(it) }
                val final = if (initial == null) syllable else syllable.removePrefix(initial)
                if (initial != null) result += initial
                // y/w are orthographic initials, absent from this model's Chinese token table.
                val normalized = when {
                    final == "you" -> "iu"
                    final == "yōu" -> "iū"
                    final == "yóu" -> "iú"
                    final == "yǒu" -> "iǔ"
                    final == "yòu" -> "iù"
                    final.startsWith("yi") -> final.drop(1)
                    final.startsWith("yī") || final.startsWith("yí") || final.startsWith("yǐ") || final.startsWith("yì") -> final.drop(1)
                    final.startsWith("yu") -> "ü" + final.drop(2)
                    final.startsWith("yū") -> "ǖ" + final.drop(2)
                    final.startsWith("yú") -> "ǘ" + final.drop(2)
                    final.startsWith("yǔ") -> "ǚ" + final.drop(2)
                    final.startsWith("yù") -> "ǜ" + final.drop(2)
                    final.startsWith("y") -> "i" + final.drop(1)
                    final.startsWith("wu") || final.startsWith("wū") || final.startsWith("wú") || final.startsWith("wǔ") || final.startsWith("wù") -> final.drop(1)
                    final.startsWith("w") -> "u" + final.drop(1)
                    else -> final
                }
                if (normalized !in tokens) return null
                result += normalized
            }
            return result.takeIf { it.isNotEmpty() }?.joinToString(" ")?.plus(" :3.0 #0.10 @custom")
        }
    }
}
