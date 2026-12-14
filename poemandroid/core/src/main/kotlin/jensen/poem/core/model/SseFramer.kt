package jensen.poem.core.model

/** Shared framing for live and buffered SSE responses. Field names and values follow SSE rules. */
internal class SseFramer {
    private val data = mutableListOf<String>()

    fun feed(line: String): String? = when {
        line.isEmpty() -> flush()
        isData(line) -> {
            data += if (line == "data") "" else line.substring(5).removePrefix(" ")
            null
        }
        else -> null
    }

    fun flush(): String? {
        if (data.isEmpty()) return null
        return data.joinToString("\n").also { data.clear() }
    }

    companion object {
        fun isData(line: String): Boolean = line == "data" || line.startsWith("data:")
    }
}
