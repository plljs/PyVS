package jensen.poem.core.model

import kotlinx.coroutines.CancellationException

data class KeyRejection(val status: Int, val retryAfterMs: Long?)

/** Every key is tried at most once within a logical request. */
suspend fun <T> withKeyRotation(
    nextKey: () -> String?,
    rejected: ((String, Long?, Int) -> Unit)?,
    rejectionOf: (T) -> KeyRejection?,
    send: suspend (String?) -> T,
): T {
    var key = nextKey()
    val attempted = mutableSetOf(key)
    while (true) {
        val result = send(key)
        val rejection = rejectionOf(result) ?: return result
        if (key == null || rejected == null) return result
        rejected(key, rejection.retryAfterMs, rejection.status)
        val next = nextKey()
        if (next.isNullOrBlank() || !attempted.add(next)) return result
        key = next
    }
}

fun keyRejectionOf(error: Throwable): KeyRejection? {
    val causes = generateSequence(error) { it.cause }.take(8).toList()
    if (causes.any { it is CancellationException || it is ModelError.TaskBudgetExceeded ||
            it is ModelError.DailyBudgetExceeded || it is ModelError.ProactiveBudgetExceeded }) return null
    return causes.firstNotNullOfOrNull {
        when (it) {
            is ModelError.RateLimited -> KeyRejection(429, it.retryAfterMs)
            is ModelError.Auth -> KeyRejection(401, null)
            is ModelError.Server -> if (it.status in setOf(401, 403, 429)) KeyRejection(it.status, null) else null
            else -> null
        }
    }
}

/** Non-chat calls report errors through exceptions, sometimes wrapped by a voice adapter. */
suspend fun <T> callWithKeyRotation(
    nextKey: () -> String?,
    rejected: ((String, Long?, Int) -> Unit)?,
    send: suspend (String?) -> T,
): T = withKeyRotation(nextKey, rejected, { result: Result<T> -> result.exceptionOrNull()?.let(::keyRejectionOf) }) { key ->
    try { Result.success(send(key)) }
    catch (cancelled: CancellationException) { throw cancelled }
    catch (error: Exception) { Result.failure(error) }
}.getOrThrow()

/** 每个逻辑请求中每把密钥最多尝试一次;预算、取消与网络错误仍由原 HTTP 调用处理。拒绝回调带上 HTTP 状态码,接线处据此区分 429 冷却与 401/403 耗尽。 */
internal suspend fun requestWithKeyRotation(
    nextKey: () -> String?,
    rejected: ((String, Long?, Int) -> Unit)?,
    send: suspend (String?) -> RawResponse,
): RawResponse = withKeyRotation(nextKey, rejected, { response ->
    if (response.status in setOf(401, 403, 429))
        KeyRejection(response.status, HttpSupport.retryAfterMs(response.retryAfter, response.body)) else null
}, send)
