package jensen.poem.happy.link

import kotlinx.serialization.json.*

/** Shared decoding for persisted desktop tools and live relay events. */
internal object ComputerToolPayload {
    private val json = Json { prettyPrint = true }

    fun value(value: JsonElement?): JsonElement? = when (value) {
        null, JsonNull -> null
        is JsonPrimitive -> if (value.isString) runCatching { Json.parseToJsonElement(value.content) }.getOrNull() ?: value else value
        else -> value
    }

    fun text(value: JsonElement?): String? = when (val parsed = value(value)) {
        null -> null
        is JsonPrimitive -> parsed.content
        else -> json.encodeToString(JsonElement.serializer(), parsed)
    }?.takeIf { it.isNotBlank() }

    fun call(id: String?, rawName: String, status: String, input: JsonElement?, output: JsonElement?): Block.ToolCall {
        val args = value(input)
        val obj = args as? JsonObject
        val function = obj?.get("function") as? JsonObject
        val nestedName = listOf("tool_name", "toolName", "name").firstNotNullOfOrNull { obj?.string(it) }
            ?: function?.string("name")
        val generic = rawName.lowercase().replace("_", "").replace("-", "").replace(" ", "") in setOf("", "tool", "toolcall", "toolresult", "unknown")
        val effectiveArgs = if (generic && nestedName != null) value(obj?.get("arguments") ?: obj?.get("input") ?: function?.get("arguments")) ?: args else args
        val fields = effectiveArgs as? JsonObject
        val name = if (generic) nestedName ?: when {
            fields?.string("command") != null || fields?.string("cmd") != null -> "Shell"
            fields?.string("file_path") != null -> "Read"
            fields?.string("query") != null -> "Search"
            else -> rawName
        } else rawName
        val out = text(output)
        val command = fields?.string("command") ?: fields?.string("cmd")
        val presentation = if (name.lowercase() in setOf("bash", "shell", "exec_command", "run_command", "powershell") && command != null) Presentation.Command(command, out) else null
        return Block.ToolCall(id, name, status, presentation, effectiveArgs, out)
    }

    private fun JsonObject.string(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content?.takeIf { it.isNotBlank() }
}
