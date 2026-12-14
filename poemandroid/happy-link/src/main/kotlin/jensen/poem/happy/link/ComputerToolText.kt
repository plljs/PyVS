package jensen.poem.happy.link

/** 一次工具调用在界面上的说法:[headline] 是一行,[detail] 是点开后看的内容(命令输出、搜索词……),没有为 null。 */
data class ToolLine(val headline: String, val detail: String?, val failed: Boolean, val running: Boolean)

/**
 * 把电脑端的工具调用(`tool_call` 块)说成一句话。电脑端有了 [Presentation] 的就按它说;
 * 没有的退回工具名,这样电脑端新增了工具,界面也不会空白或崩溃,只是说得朴素。
 * 文字是英文的技术说法(命令、文件名本来就不翻译),界面外壳的文案在字符串资源里。
 */
object ComputerToolText {
    private const val DETAIL_LIMIT = 4_000

    fun line(call: Block.ToolCall): ToolLine {
        val running = call.status == "running" || call.status == "pending"
        val failed = call.status == "failed" || call.status == "error"
        val (headline, detail) = when (val p = call.presentation) {
            is Presentation.Command -> "Ran ${p.command.lineOne()}" to p.output
            is Presentation.Exploration -> explore(p) to null
            is Presentation.Search -> "Searched ${p.target}: ${p.query}" to null
            is Presentation.FileDiff -> diff(p) to null
            is Presentation.Media -> "Showed ${p.items.size} ${if (p.items.size == 1) "item" else "items"}" to null
            is Presentation.Artifact -> "Made ${p.title ?: p.artifactType ?: "an artifact"}" to null
            is Presentation.UserInput -> "Asked you ${p.prompts.size} ${if (p.prompts.size == 1) "question" else "questions"}" to null
            is Presentation.AgentSpawn -> "Started a helper${p.model?.let { " ($it)" }.orEmpty()}" to null
            is Presentation.Terminal -> "Typed into a terminal${p.command?.let { ": ${it.lineOne()}" }.orEmpty()}" to null
            null -> humanize(call.name) to null
        }
        return ToolLine(
            headline = if (running) headline.replaceFirst("Ran ", "Running ") else headline,
            detail = details(call.arguments, detail ?: call.output),
            failed = failed,
            running = running,
        )
    }

    private fun details(arguments: kotlinx.serialization.json.JsonElement?, output: String?): String? {
        // Bound inputs separately so a large patch cannot hide the returned output.
        val input = ComputerToolPayload.text(arguments)?.takeUnless { it == "{}" }?.let {
            "Input\n" + if (it.length > 1000) it.take(1000) + "…" else it
        }
        val combined = listOfNotNull(input, output?.trim()?.takeIf { it.isNotEmpty() }).joinToString("\n\n")
        return combined.takeIf { it.isNotBlank() }?.let { if (it.length > DETAIL_LIMIT) it.take(DETAIL_LIMIT) + "…" else it }
    }

    private fun explore(p: Presentation.Exploration): String {
        val reads = p.operations.filter { it.kind == "read" }.mapNotNull { it.name }
        val rest = p.operations.size - reads.size
        return when {
            reads.isNotEmpty() && rest == 0 -> "Read ${reads.joinToString(", ")}"
            reads.isEmpty() -> "Explored ${p.operations.size} ${if (p.operations.size == 1) "place" else "places"}"
            else -> "Read ${reads.joinToString(", ")} and explored $rest more"
        }
    }

    private fun diff(p: Presentation.FileDiff): String {
        val first = p.files.firstOrNull() ?: return "Changed files"
        val verb = when (first.kind) { "add" -> "Created"; "delete" -> "Deleted"; else -> "Edited" }
        val counts = listOfNotNull(first.added?.let { "+$it" }, first.deleted?.let { "−$it" }).joinToString(" ")
        val more = if (p.files.size > 1) " and ${p.files.size - 1} more" else ""
        return "$verb ${first.path}${if (counts.isNotEmpty()) " $counts" else ""}$more"
    }

    /** `read_file` → "Read file";带命名空间的 `mcp__server__tool` → "tool"。 */
    internal fun humanize(name: String): String {
        val base = name.substringAfterLast("__").ifBlank { name }
        val words = base.replace('_', ' ').replace('-', ' ').trim()
        return words.replaceFirstChar { it.uppercase() }.ifBlank { "Tool call" }
    }

    private fun String.lineOne(): String = lineSequence().firstOrNull { it.isNotBlank() }?.trim()?.let { if (it.length > 120) it.take(120) + "…" else it }.orEmpty()
}
