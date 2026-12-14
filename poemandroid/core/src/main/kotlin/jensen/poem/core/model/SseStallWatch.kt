package jensen.poem.core.model

import java.net.SocketTimeoutException

/** Socket reads alone cannot time out a gateway that sends keepalive comments forever. */
internal class SseStallWatch(
    readTimeoutMs: Long,
    private val now: () -> Long = { System.nanoTime() / 1_000_000 },
) {
    private val limitMs = readTimeoutMs.coerceAtMost(Long.MAX_VALUE / 2) * 2
    private var lastDataAt = now()

    fun onData() { lastDataAt = now() }

    fun stalled(): SocketTimeoutException? {
        if (limitMs <= 0) return null
        val elapsed = now() - lastDataAt
        return if (elapsed < limitMs) null else SocketTimeoutException(
            "no SSE data for ${elapsed / 1000} s (keep-alive lines only)",
        )
    }
}
