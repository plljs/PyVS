package jensen.poem.happy.link

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/**
 * 电脑 GUI 的消息(`sessions.messages` 的应答)还原成界面的 [Message]。
 * 电脑一条消息有正文、思考、过程(文字和工具交错)三部分;这里按显示顺序排成块。
 */
object DesktopMessages {
    fun parse(o: JsonObject): Message? {
        val id = o.str("id") ?: return null
        val role = when (o.str("role")) {
            "user" -> "user"
            "assistant" -> "agent"
            "system" -> if (o.str("status") == "command") "agent" else return null
            else -> return null
        }
        val time = (o["timestamp"] as? JsonPrimitive)?.content?.toDoubleOrNull()?.toLong() ?: 0L
        val blocks = ArrayList<Block>()
        o.str("thinking")?.takeIf { it.isNotBlank() }?.let { blocks += Block.Reasoning(it) }
        val items = (o["process_items"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }
        for (item in items) when (item.str("type")) {
            "text" -> item.str("text")?.takeIf { it.isNotBlank() }?.let { blocks += Block.Text(it) }
            "tool" -> (item["tool"] as? JsonObject)?.let { blocks += tool(it) }
        }
        // Older desktop versions store tool rows outside process_items.
        val tools = (o["tool_uses"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }
        val legacy = o["tool_use"] as? JsonObject
        val known = blocks.filterIsInstance<Block.ToolCall>().mapNotNull { it.id }.toMutableSet()
        for (t in tools + listOfNotNull(legacy)) {
            val call = tool(t)
            if (call.id != null && !known.add(call.id)) continue
            if (call.id == null && blocks.filterIsInstance<Block.ToolCall>().any { it == call }) continue
            blocks += call
        }
        val body = o.str("content").orEmpty()
        // 过程里已经有文字就不再重复正文
        if (blocks.none { it is Block.Text } && body.isNotBlank()) blocks += Block.Text(body)
        if (blocks.isEmpty()) return null
        val status = when {
            role == "user" -> "accepted"
            o.str("status") == "command" && id.startsWith("poem-control-") -> "command-control"
            o.str("status") == "command" -> "command"
            else -> null
        }
        return Message(id, role, time, blocks, status = status)
    }

    private fun tool(t: JsonObject): Block.ToolCall {
        val ok = (t["success"] as? JsonPrimitive)?.content == "true"
        val status = t.str("status") ?: if (ok) "completed" else "failed"
        return ComputerToolPayload.call(
            t.str("tool_use_id") ?: t.str("id"), t.str("tool_name") ?: t.str("name").orEmpty(), status,
            t["input"] ?: t["arguments"],
            t["error"]?.takeIf { ComputerToolPayload.text(it) != null }
                ?: t["result"]?.takeUnless { it is JsonNull } ?: t["output"],
        )
    }

    private fun JsonObject.str(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content
}
