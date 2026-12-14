package jensen.poem.happy.link

import kotlinx.serialization.json.JsonObject

/**
 * 一个电脑会话此刻的样子,界面只读它:按时间排好的消息、正在跑的那一轮、等着人回答的问题。
 * 纯数据,不含 Android 类型,所以能在 JVM 上直接测试。
 */
data class ComputerChatState(
    val agent: ConversationAgent? = null,
    /** 历史和实时消息,旧的在前。 */
    val messages: List<Message> = emptyList(),
    /** 历史读过了(或没有历史可读)。 */
    val loaded: Boolean = false,
    /** 还有更早的历史没读。 */
    val hasMore: Boolean = false,
    val loadingOlder: Boolean = false,
    /** 这一轮正在跑:显示"停止"而不是"发送"。 */
    val running: Boolean = false,
    /** 等着人回答的问题;`isPermission` 为真的是权限批准。 */
    val question: Question? = null,
    /** 发出去、电脑还没确认的消息 id(显示为发送中)。 */
    val sending: Set<String> = emptySet(),
    /** 上一次动作为什么没成,界面显示一次后清掉。 */
    val failure: String? = null,
    val slashCommands: List<SlashCommand> = emptyList(),
) {
    val title: String get() = agent?.title.orEmpty()
}

/**
 * 把会话的历史页和事件流并成 [ComputerChatState]。每个方法只改内存里的状态并返回新的快照,
 * 不做网络,所以事件到来的各种顺序(先 delta 后 created、重复的 created、run 结束)都能在测试里重放。
 */
class ComputerChatReducer(initial: ComputerChatState = ComputerChatState()) {
    var state: ComputerChatState = initial
        private set

    /** 消息按 id 去重,保持首次出现的顺序;同 id 再来是更新。 */
    private val byId = LinkedHashMap<String, Message>()

    private fun publish(change: (ComputerChatState) -> ComputerChatState): ComputerChatState {
        state = change(state.copy(messages = byId.values.sortedWith(compareBy({ it.createdAt }, { it.id }))))
        return state
    }

    /** 读到的一页历史(一页是若干整轮)。[older] 为真是更早的一页,不动"正在跑"。 */
    fun history(page: MessagesPage, older: Boolean = false): ComputerChatState {
        page.runs.forEach { run -> run.messages.forEach { byId[it.id] = it } }
        return publish { s ->
            s.copy(
                loaded = true,
                hasMore = page.hasMore,
                running = if (older) s.running else page.runs.lastOrNull()?.let { it.endedAt == null && it.status == "running" } ?: s.running,
            )
        }
    }

    fun bootstrap(boot: Bootstrap): ComputerChatState {
        boot.pending.forEach { byId[it.id] = it }
        return publish { it.copy(agent = boot.agent, running = boot.agent.isWorking, slashCommands = boot.slashCommands ?: it.slashCommands) }
    }

    fun commands(commands: List<SlashCommand>): ComputerChatState = publish { it.copy(slashCommands = commands) }

    fun question(question: Question?): ComputerChatState =
        publish { it.copy(question = question?.takeIf { q -> q.status == "pending" }) }

    /** 本机刚发出一条:先显示出来,等电脑回 `message.created` 时换成真的。 */
    fun optimistic(message: Message): ComputerChatState {
        byId[message.id] = message
        return publish { it.copy(sending = it.sending + message.id) }
    }


    /** 中继(Happy v1)一侧:把一条已经整理好的消息放进来(同 id 是更新)。 */
    fun put(message: Message): ComputerChatState {
        byId[message.id] = message
        return publish { it.copy(sending = it.sending - message.id, loaded = true) }
    }

    /** A complete idle desktop snapshot also removes messages deleted by rollback. */
    fun replaceHistory(messages: List<Message>): ComputerChatState {
        val pending = byId.filterKeys { it in state.sending }
        byId.clear()
        messages.forEach { byId[it.id] = it }
        pending.forEach { (id, message) -> byId.putIfAbsent(id, message) }
        val confirmed = messages.mapTo(mutableSetOf()) { it.id }
        return publish { it.copy(loaded = true, hasMore = false, running = false, sending = it.sending - confirmed) }
    }

    /** A partial desktop page never deletes messages outside the requested window. */
    fun desktopPage(messages: List<Message>, hasMore: Boolean, replace: Boolean): ComputerChatState {
        if (replace) replaceHistory(messages) else messages.forEach { byId[it.id] = it }
        return publish { it.copy(loaded = true, hasMore = hasMore) }
    }

    fun loadingOlder(on: Boolean): ComputerChatState = publish { it.copy(loadingOlder = on) }

    /** 中继一侧:一轮开始/结束。 */
    fun running(on: Boolean): ComputerChatState = publish { it.copy(running = on) }

    /** 中继一侧:会话的标题等,由元数据给出。 */
    fun titled(title: String?): ComputerChatState = publish { it.copy(agent = (it.agent ?: ConversationAgent("relay", null, null, title, "idle", null, null, null, null, 0, 0, true)).copy(title = title)) }

    fun failed(text: String): ComputerChatState = publish { it.copy(failure = text) }

    fun failureShown(): ComputerChatState = publish { it.copy(failure = null) }

    /** 一条事件流里的事件。不认识的类型忽略,所以电脑端加了新事件也不会弄坏界面。 */
    fun event(event: AgentEvent): ComputerChatState {
        val payload = event.data
        when (event.type) {
            "message.created", "message.updated" -> {
                val message = Message.parse(payload["message"]) ?: return state
                byId[message.id] = message
                return publish { it.copy(sending = it.sending - message.id) }
            }
            "message.delta" -> {
                val id = payload.str("messageId") ?: return state
                val index = payload.int("blockIndex") ?: return state
                val append = payload.str("append") ?: return state
                val message = byId[id] ?: return state
                byId[id] = message.growing(index, payload.int("offset"), append) ?: return state
                return publish { it }
            }
            "message.deleted" -> {
                val id = payload.str("messageId") ?: return state
                byId.remove(id)
                return publish { it.copy(sending = it.sending - id) }
            }
            "run.started", "run.boundary" -> return publish { it.copy(running = true, agent = it.agent?.copy(status = "working")) }
            "run.finished" -> return publish { it.copy(running = false, agent = it.agent?.copy(status = "idle")) }
            "agent.updated" -> {
                val changes = payload["changes"] as? JsonObject ?: return state
                return publish { s ->
                    val merged = s.agent?.merge(changes)
                    s.copy(agent = merged, running = merged?.isWorking ?: s.running)
                }
            }
            "question.created" -> {
                val question = Question.parse(payload["question"]) ?: return state
                return publish { it.copy(question = question.takeIf { q -> q.status == "pending" }) }
            }
            "question.updated" -> {
                val id = payload.str("questionId") ?: return state
                val status = (payload["changes"] as? JsonObject).str("status")
                // 在别处(或这里)答过了:卡片收起来
                if (state.question?.id == id && status != null && status != "pending") return publish { it.copy(question = null) }
            }
        }
        return state
    }

    private fun JsonObject?.str(key: String): String? = (this?.get(key) as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { it.isString }?.content
    private fun JsonObject.int(key: String): Int? = (this[key] as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { !it.isString }?.content?.toDoubleOrNull()?.toInt()
}

/**
 * `message.delta`:第 [index] 个块接上 [append]。[offset] 是这段话该接在哪个位置——和已有长度对不上说明漏了一段,
 * 返回 null 让调用方整条重读,不拼出错的文字。
 */
internal fun Message.growing(index: Int, offset: Int?, append: String): Message? {
    val block = content.getOrNull(index) ?: return null
    val text = when (block) {
        is Block.Text -> block.text
        is Block.Reasoning -> block.text
        else -> return null
    }
    if (offset != null && offset != text.length) return null
    val grown: Block = when (block) {
        is Block.Text -> block.copy(text = text + append)
        is Block.Reasoning -> block.copy(text = text + append)
        else -> return null
    }
    return copy(content = content.toMutableList().also { it[index] = grown })
}
