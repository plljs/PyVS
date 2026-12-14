package jensen.poem.happy.link

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/**
 * 把中继上解密后的消息体(电脑端 `envelope.rs` 的 9 种事件、手机自己发的用户消息)还原成界面吃的 [Message]。
 * 纯逻辑、不碰网络。电脑端一轮(`turn`)的事件按顺序并成一条 agent 消息:文字、思考、工具调用依次是它的块;
 * 同一个消息 id 反复 [feed] 是更新,所以界面拿到的永远是整条的最新样子。
 */
class RelayMapper(
    /**
     * 这个映射器服务的电脑会话 id;null 表示载体中继会话本身。
     * 多个电脑会话共用同一个载体会话的消息流,所以每条带 `target`(agent 事件在 content 里,用户消息在 meta 里)的消息
     * 只给 target 相同的映射器;不带 `target` 的旧消息保持原行为(任何映射器都收)。
     */
    private val target: String? = null,
) {
    private val turns = LinkedHashMap<String, Turn>()
    private var open: String? = null

    private class Turn(val id: String, val startedAt: Long) {
        val blocks = ArrayList<Block>()
        var ended = false
    }

    /** 一条消息体喂进来的结果:要放进界面的消息(可能没有),以及这一轮是否在跑的变化。 */
    class Fed(val messages: List<Message>, val running: Boolean?, val title: String? = null)

    /** 此刻是否有一轮没结束。 */
    val running: Boolean get() = open != null

    fun feed(body: JsonElement, fallbackId: String, fallbackTime: Long): Fed {
        val o = body as? JsonObject ?: return NOTHING
        if (!accepts(o)) return NOTHING
        return when ((o["role"] as? JsonPrimitive)?.content) {
            "user" -> userMessage(o, fallbackId, fallbackTime)
            "session" -> sessionEvent(o["content"] as? JsonObject ?: return NOTHING, fallbackTime)
            else -> NOTHING
        }
    }

    /** 这条消息是不是给本映射器(电脑会话)的。 */
    private fun accepts(o: JsonObject): Boolean {
        val role = o.str("role")
        val tag = if (role == "user") (o["meta"] as? JsonObject)?.str("target")
        else (o["content"] as? JsonObject)?.str("target")
        // 用户消息:没有 target 的只属于载体会话;agent 事件:没有 target 的旧消息保持兼容,谁都收
        if (tag.isNullOrEmpty()) return role != "user" || target == null
        return tag == target
    }

    private fun userMessage(o: JsonObject, id: String, time: Long): Fed {
        val content = o["content"] as? JsonObject ?: return NOTHING
        if (content.str("type") != "text") return NOTHING
        val text = content.str("text") ?: return NOTHING
        return Fed(listOf(Message(id, "user", time, listOf(Block.Text(text)), status = "accepted")), null)
    }

    private fun sessionEvent(c: JsonObject, fallbackTime: Long): Fed {
        val ev = c["ev"] as? JsonObject ?: return NOTHING
        val time = c.long("time") ?: fallbackTime
        val role = c.str("role")
        if (role == "user") {
            // 别的客户端以事件形式发的用户文字
            val text = if (ev.str("t") == "text") ev.str("text") else null
            return if (text == null) NOTHING else Fed(listOf(Message(c.str("id") ?: "user-$time", "user", time, listOf(Block.Text(text)), status = "accepted")), null)
        }
        val turnId = c.str("turn") ?: return NOTHING
        val turn = turns.getOrPut(turnId) { Turn(turnId, time) }
        var running: Boolean? = null
        var title: String? = null
        var service: Message? = null
        when (ev.str("t")) {
            "turn-start" -> { open = turnId; running = true }
            "start" -> if (target == null) title = ev.str("title") // 载体会话的标题不该覆盖电脑会话的标题
            "text" -> {
                val text = ev.str("text").orEmpty()
                if (text.isNotEmpty()) {
                    val last = turn.blocks.lastOrNull()
                    if (ev["thinking"].isTrue() && last is Block.Reasoning) {
                        turn.blocks[turn.blocks.lastIndex] = last.copy(text = last.text + text)
                    } else if (!ev["thinking"].isTrue() && last is Block.Text) {
                        turn.blocks[turn.blocks.lastIndex] = last.copy(text = last.text + text)
                    } else {
                        turn.blocks += if (ev["thinking"].isTrue()) Block.Reasoning(text) else Block.Text(text)
                    }
                }
            }
            "service" -> service = Message(c.str("id") ?: "service-$time", "service", time, listOf(Block.Text(ev.str("text").orEmpty())))
            "tool-call-start" -> turn.blocks += toolCall(ev)
            "tool-call-end" -> {
                val call = ev.str("call")
                val at = turn.blocks.indexOfFirst { it is Block.ToolCall && it.id == call }
                if (at >= 0) {
                    val old = turn.blocks[at] as Block.ToolCall
                    // 电脑端附的工具输出摘要:命令的放进命令块,其余放 output,界面点开可看
                    val output = ComputerToolPayload.text(ev["output"])
                    val presentation = (old.presentation as? Presentation.Command)?.let { if (output != null) it.copy(output = output) else it } ?: old.presentation
                    turn.blocks[at] = old.copy(status = "completed", presentation = presentation, output = output ?: old.output)
                }
            }
            "file" -> turn.blocks += Block.Text("📎 " + ev.str("name").orEmpty())
            "turn-end" -> {
                turn.ended = true
                // 这一轮失败或被取消:没做完的工具调用标成失败,不让它一直转圈
                val failed = ev.str("status") != "completed"
                if (failed) for (i in turn.blocks.indices) {
                    val b = turn.blocks[i]
                    if (b is Block.ToolCall && b.status == "running") turn.blocks[i] = b.copy(status = "failed")
                }
                if (open == turnId) open = null
                running = false
            }
            "stop" -> { open = null; running = false }
            else -> return NOTHING
        }
        val messages = buildList {
            if (turn.blocks.isNotEmpty()) add(Message("turn-$turnId", "agent", turn.startedAt, turn.blocks.toList(), runId = turnId))
            service?.let { add(it) }
        }
        return Fed(messages, running, title)
    }

    private fun toolCall(ev: JsonObject): Block.ToolCall {
        val name = ev.str("name").orEmpty()
        val args = ev["args"] as? JsonObject
        val presentation = when (name) {
            "Bash" -> args?.str("command")?.let { Presentation.Command(it, null) }
            "Read" -> (args?.str("file_path") ?: args?.str("path"))?.let { Presentation.Exploration.reads(it.substringAfterLast('/').substringAfterLast('\\')) }
            else -> null
        }
        val parsed = ComputerToolPayload.call(ev.str("call"), name, "running", ev["args"], null)
        return if (presentation != null) parsed.copy(presentation = presentation) else parsed
    }

    private fun JsonObject.str(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content
    private fun JsonObject.long(key: String): Long? = (this[key] as? JsonPrimitive)?.takeIf { !it.isString }?.content?.toDoubleOrNull()?.toLong()
    private fun JsonElement?.isTrue() = (this as? JsonPrimitive)?.takeIf { !it.isString }?.content == "true"

    private companion object {
        val NOTHING = Fed(emptyList(), null)
    }
}

/**
 * 电脑端 `agentState` 里等人批准的工具请求([RelayMapper] 管消息,这里管批准卡片)。
 * `requests` 是 `{id: {tool, arguments, createdAt}}`;最早的一条先问,答完再问下一条。
 */
object RelayPermissions {
    const val ALLOW = "Allow"
    const val DENY = "Deny"
    const val PROMPT = "decision"

    fun pending(agentState: JsonObject?): Question? {
        val requests = agentState?.get("requests") as? JsonObject ?: return null
        val (id, request) = requests.entries
            .mapNotNull { (id, r) -> (r as? JsonObject)?.let { id to it } }
            .minByOrNull { (_, r) -> ((r["createdAt"] as? JsonPrimitive)?.content?.toDoubleOrNull() ?: 0.0) }
            ?: return null
        val tool = (request["tool"] as? JsonPrimitive)?.content.orEmpty().ifBlank { "tool" }
        if (tool == ASK_TOOL) return asked(id, request["arguments"] as? JsonObject)
        val args = request["arguments"] as? JsonObject
        val detail = describe(args)
        val fromGui = (args?.get("origin") as? JsonPrimitive)?.content == "gui"
        // 电脑 GUI 的请求带该请求真正支持的决策(允许、本会话允许、总是允许、拒绝…);CLI 的只有允许/拒绝
        val decisions = (args?.get("decisions") as? kotlinx.serialization.json.JsonArray).orEmpty()
            .mapNotNull { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content }
            .filter { it in GUI_DECISIONS }
            .ifEmpty { listOf("allow", "deny") }
        val options = if (fromGui) decisions.map { Question.Option(it, null) } else listOf(Question.Option(ALLOW, null), Question.Option(DENY, null))
        return Question(
            id = id,
            status = "pending",
            context = detail,
            prompts = listOf(Question.Prompt(PROMPT, null, "Allow $tool?", false, options, null)),
            permissionFrom = null,
            isPermission = true,
            fromGui = fromGui,
        )
    }

    /** 电脑 GUI 权限弹窗的全部决策词(与电脑端 submit_permission 一致)。 */
    val GUI_DECISIONS = setOf("allow", "allow_session", "allow_poem_session", "allow_global_poem_session", "apply_suggestions", "always_allow", "deny")

    /** 每个等待中的弹窗属于哪个电脑会话(弹窗内容里的 sessionId)。 */
    fun waitingSessionIds(agentState: JsonObject?): List<String> =
        (agentState?.get("requests") as? JsonObject).orEmpty().values.mapNotNull { r ->
            ((r as? JsonObject)?.get("arguments") as? JsonObject)?.get("sessionId")?.let { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content }
        }

    /** 等待中的请求/提问总数(含队首)。多个弹窗同时在等时,界面据此提示"还有 N 个"。 */
    fun pendingCount(agentState: JsonObject?): Int = (agentState?.get("requests") as? JsonObject)?.size ?: 0

    /** 电脑上的 AskUserQuestion:每个问题一个 prompt,答案按问题原文对应。 */
    private fun asked(id: String, args: JsonObject?): Question? {
        val questions = (args?.get("questions") as? kotlinx.serialization.json.JsonArray).orEmpty().mapNotNull { it as? JsonObject }
        if (questions.isEmpty()) return null
        fun JsonObject.s(k: String) = (this[k] as? JsonPrimitive)?.takeIf { it.isString }?.content
        val prompts = questions.mapIndexedNotNull { i, q ->
            val text = q.s("question") ?: return@mapIndexedNotNull null
            val options = (q["options"] as? kotlinx.serialization.json.JsonArray).orEmpty().mapNotNull { it as? JsonObject }
                .mapNotNull { o -> o.s("label")?.let { Question.Option(it, o.s("description")) } }
            Question.Prompt(text, q.s("header"), text, (q["multiSelect"] as? JsonPrimitive)?.content == "true", options, null)
        }
        if (prompts.isEmpty()) return null
        return Question(id = id, status = "pending", context = null, prompts = prompts, permissionFrom = null, isPermission = false)
    }

    const val ASK_TOOL = "AskUserQuestion"

    /** 命令、路径这类最能说明"要做什么"的参数,一行;都没有就不说。 */
    private fun describe(args: JsonObject?): String? {
        if (args == null) return null
        for (key in listOf("command", "file_path", "path", "url", "pattern", "query")) {
            val v = (args[key] as? JsonPrimitive)?.takeIf { it.isString }?.content?.trim()
            if (!v.isNullOrEmpty()) return if (v.length > 300) v.take(300) + "…" else v
        }
        return null
    }
}
