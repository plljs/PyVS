package jensen.poem.happy.link

import kotlinx.serialization.json.JsonObject

/** 侧栏里电脑的一条会话:任务(task)或机器人(bot)各有一个对话 agent。 */
data class ComputerChatItem(
    /** 对话 agent 的 id:打开会话、发消息都用它。 */
    val agentId: String,
    val title: String,
    val isBot: Boolean,
    /** 这一轮正在跑。 */
    val working: Boolean,
    /** 有问题或权限请求在等人回答。 */
    val needsYou: Boolean,
    val updatedAt: Long,
    /** 会话的工作目录(项目);没有为空。侧栏按它分组。 */
    val workDir: String = "",
    /** 消息条数;0 = 还没发过话(电脑上刚建的空会话)。 */
    val messageCount: Int = -1,
)

/** `GET /v0/bootstrap/desktop` 里的任务和机器人,整理成侧栏要的列表。 */
object ComputerHome {
    /** 没归档、用户看得见、有对话 agent 的;有人要回答的排最前,其余新的在前。 */
    fun items(boot: WireDesktopBootstrap): List<ComputerChatItem> {
        val tasks = boot.tasks.mapNotNull { decode(it, WireTask.serializer()) }
            .filter { it.archivedAt == null }
            .mapNotNull { task -> task.agent?.let { item(task.name, it, bot = false) } }
        val bots = boot.bots.mapNotNull { decode(it, WireBot.serializer()) }
            .filter { it.archivedAt == null && it.status == "active" }
            .mapNotNull { bot -> bot.agent?.let { item(bot.name, it, bot = true) } }
        return (tasks + bots).sortedWith(compareByDescending<ComputerChatItem> { it.needsYou }.thenByDescending { it.updatedAt })
    }

    private fun item(name: String, agent: WireAgent, bot: Boolean): ComputerChatItem? {
        if (!agent.visible || agent.archivedAt != null) return null
        return ComputerChatItem(
            agentId = agent.id,
            title = name.ifBlank { agent.title.orEmpty() }.ifBlank { agent.id },
            isBot = bot,
            working = agent.working,
            needsYou = agent.pendingQuestionId != null,
            updatedAt = agent.updatedAt,
        )
    }

    /** 一条读不出来(电脑端加了新字段、少了必填字段)就跳过,不让整个列表空掉。 */
    private fun <T> decode(json: JsonObject, serializer: kotlinx.serialization.KSerializer<T>): T? =
        runCatching { AgentClient.json.decodeFromJsonElement(serializer, json) }.getOrNull()
}
