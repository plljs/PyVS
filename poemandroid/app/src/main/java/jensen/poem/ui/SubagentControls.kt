package jensen.poem.ui

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull

internal data class SubagentItem(
    val id: String,
    val name: String,
    val status: String,
    val currentTask: String?,
    val error: String?,
    val backgrounded: Boolean = false,
    val output: String? = null,
    val supportsInterrupt: Boolean = false,
)

internal object SubagentControls {
    private val active = setOf("pending", "running", "working", "waiting", "waiting_for_message")
    fun canResume(status: String) = status in setOf("waiting", "waiting_for_message", "interrupted")
    fun canStop(status: String) = status in active || status == "interrupted"
    fun canMessage(status: String) = canStop(status) || status == "completed"
    fun canInterrupt(agent: SubagentItem) = agent.supportsInterrupt && agent.backgrounded && agent.status in setOf("running", "working")
    fun isExecuting(status: String) = status in setOf("pending", "running", "working")
}

/** Only an explicit JSON boolean opts into the newly added background control. */
internal fun parseSubagents(response: JsonObject): List<SubagentItem> {
    val capability = (response["capabilities"] as? JsonObject)?.get("interrupt") as? JsonPrimitive
    val supportsInterrupt = capability?.takeUnless { it.isString }?.booleanOrNull == true
    return (response["agents"] as? JsonArray).orEmpty().mapNotNull { element ->
        val item = element as? JsonObject ?: return@mapNotNull null
        fun text(key: String) = (item[key] as? JsonPrimitive)
            ?.takeIf { it !is JsonNull && it.isString }?.content
        val id = text("id")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
        SubagentItem(
            id, text("name")?.ifBlank { null } ?: id, text("status").orEmpty(),
            text("current_task")?.ifBlank { null }, text("error")?.ifBlank { null },
            (item["backgrounded"] as? JsonPrimitive)?.takeUnless { it.isString }?.booleanOrNull == true,
            text("output"), supportsInterrupt,
        )
    }
}

/** Observe external resume/reopen; periodically reconcile history even if a quick turn had identical metadata. */
internal suspend fun <T> pollSubagentDetail(
    initial: SubagentItem,
    readAgent: suspend () -> SubagentItem,
    readTranscript: suspend () -> T,
    isCurrent: () -> Boolean,
    onAgent: (SubagentItem) -> Unit,
    onTranscript: (T) -> Unit,
    onError: (Exception?) -> Unit,
    intervalMillis: Long = 2_000,
) {
    var current = initial
    var lastTranscriptAgent: SubagentItem? = null
    var unchangedPolls = 0
    while (currentCoroutineContext().isActive && isCurrent()) {
        var failure: Exception? = null
        try {
            val observed = readAgent()
            currentCoroutineContext().ensureActive()
            if (!isCurrent()) return
            current = observed
            onAgent(observed)
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            failure = error
        }
        currentCoroutineContext().ensureActive()
        if (!isCurrent()) return
        unchangedPolls++
        if (current != lastTranscriptAgent || SubagentControls.isExecuting(current.status) || unchangedPolls >= 15) {
            try {
                val transcript = readTranscript()
                currentCoroutineContext().ensureActive()
                if (!isCurrent()) return
                onTranscript(transcript)
                lastTranscriptAgent = current
                unchangedPolls = 0
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                failure = error
            }
        }
        currentCoroutineContext().ensureActive()
        if (!isCurrent()) return
        onError(failure)
        delay(intervalMillis)
    }
}
