package jensen.poem.ui

import jensen.poem.happy.link.Block
import jensen.poem.happy.link.Presentation
import kotlinx.serialization.json.*

internal data class ToolCodeSection(val language: String, val text: String)

/** Render tool data as literal code, never as executable HTML or Markdown. */
internal object ComputerToolCode {
    private val pretty = Json { prettyPrint = true }
    fun sections(call: Block.ToolCall): List<ToolCodeSection> = buildList {
        val args = parse(call.arguments) as? JsonObject
        val name = call.name.substringAfterLast("__").substringAfterLast('.').lowercase()
        val command = (call.presentation as? Presentation.Command)?.command
            ?: args?.string("command") ?: args?.string("cmd") ?: args?.string("script")
        val terminal = call.presentation as? Presentation.Terminal
        val shell = when {
            "powershell" in name || "pwsh" in name || command?.let { "\$env:" in it.lowercase() || "\${env:" in it.lowercase() || Regex("(?i)^\\s*(?:powershell|pwsh)(?:\\.exe)?\\b").containsMatchIn(it) } == true
                || args?.string("shell")?.let { "powershell" in it.lowercase() || "pwsh" in it.lowercase() } == true -> "powershell"
            name in setOf("bash", "shell", "exec_command", "run_command", "terminal") -> "shell"
            else -> "text"
        }
        if (command != null) add(ToolCodeSection(shell, command))
        else if (terminal != null) add(ToolCodeSection("shell", terminal.command ?: terminal.input))
        val input = parse(call.arguments)
        if (input != null && input.toString() != "{}") {
            val remaining = if (command != null && args != null) JsonObject(args.filterKeys { it !in setOf("command", "cmd", "script") }) else input
            if (remaining.toString() != "{}") add(ToolCodeSection(if (remaining is JsonPrimitive) "text" else "json", literal(remaining)))
        }
        val path = args?.string("file_path") ?: args?.string("path") ?: args?.string("file")
            ?: (call.presentation as? Presentation.Exploration)?.operations?.firstOrNull { it.kind == "read" }?.name
        val outputLanguage = if (call.presentation is Presentation.FileDiff || name in setOf("edit", "apply_patch", "write_patch")) "diff" else language(path)
        val output = (call.presentation as? Presentation.Command)?.output ?: call.output
        if (!output.isNullOrBlank()) {
            val parsed = parse(JsonPrimitive(output))
            val wrapped = parsed is JsonObject && parsed.keys.any { it in setOf("stdout", "stderr", "output", "content", "text", "file") }
                || parsed is JsonArray && parsed.isNotEmpty() && parsed.all { it is JsonObject && it.string("type") == "text" }
            // A file that happens to contain JSON must retain its original whitespace when copied.
            if (wrapped) output(parsed, outputLanguage, 0, this)
            else add(ToolCodeSection(if (outputLanguage == "text" && (parsed is JsonObject || parsed is JsonArray)) "json" else outputLanguage, output))
        }
    }

    fun language(path: String?): String = when (val ext = path?.substringAfterLast('\\')?.substringAfterLast('/')?.substringAfterLast('.', "")?.lowercase()) {
        "ps1", "psm1", "psd1" -> "powershell"
        "sh", "bash", "zsh" -> "shell"
        "kt", "kts" -> "kotlin"
        "py" -> "python"
        "js", "jsx", "mjs", "cjs" -> "javascript"
        "ts", "tsx" -> "typescript"
        "yml" -> "yaml"
        "md", "mdx" -> "markdown"
        "bat", "cmd" -> "batch"
        null, "" -> "text"
        else -> ext
    }

    private fun output(value: JsonElement?, language: String, depth: Int, target: MutableList<ToolCodeSection>) {
        if (value == null) return
        if (depth < 4 && value is JsonObject) {
            val contentKeys = setOf("stdout", "stderr", "output", "content", "text", "file")
            val content = value.filter { (key, v) -> key in contentKeys && v !is JsonNull && (v !is JsonPrimitive || v.isString) }
            if (content.isNotEmpty()) {
                content.values.forEach { output(it, language, depth + 1, target) }
                val metadata = JsonObject(value.filterKeys { it !in content.keys })
                if (metadata.isNotEmpty()) target.add(ToolCodeSection("json", literal(metadata)))
                return
            }
        }
        if (depth < 4 && value is JsonArray && value.isNotEmpty() && value.all { it is JsonObject && it.string("type") == "text" }) {
            value.forEach { output((it as JsonObject)["text"], language, depth + 1, target) }
            return
        }
        val text = literal(value)
        if (text.isNotBlank()) target.add(ToolCodeSection(if (value is JsonObject || value is JsonArray) "json" else language, text))
    }

    private fun parse(value: JsonElement?): JsonElement? = when {
        value == null || value is JsonNull -> null
        value is JsonPrimitive && value.isString -> {
            val text = value.content.trim()
            if (text.startsWith('{') || text.startsWith('[')) runCatching { Json.parseToJsonElement(text) }.getOrDefault(value) else value
        }
        else -> value
    }
    private fun literal(value: JsonElement): String = if (value is JsonPrimitive) value.content else pretty.encodeToString(JsonElement.serializer(), value)
    private fun JsonObject.string(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content?.takeIf { it.isNotBlank() }
}
