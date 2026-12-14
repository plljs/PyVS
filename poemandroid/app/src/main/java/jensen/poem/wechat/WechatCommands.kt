package jensen.poem.wechat

/** Only reserved management words are intercepted; desktop/plugin commands keep their arguments. */
data class WechatCommand(val name: String, val arguments: String)

object WechatCommands {
    private val syntax = Regex("^/([A-Za-z][A-Za-z0-9._:-]*)(?:\\s+([\\s\\S]*))?$")
    private val local = setOf("help", "sessions", "chats", "switch", "phone", "computer", "mode", "status", "commands", "desktop")

    fun parse(text: String): WechatCommand? {
        if (text.trim() == "/") return WechatCommand("help", "")
        val match = syntax.matchEntire(text.trim()) ?: return null
        jensen.poem.happy.link.SlashCommands.liveControl(text)?.let { return WechatCommand("native-control", text.trim()) }
        val name = match.groupValues[1].lowercase()
        val args = match.groupValues[2].trim()
        if (name == "poem") {
            if (args.isEmpty()) return WechatCommand("help", "")
            val parts = args.split(Regex("\\s+"), limit = 2)
            return WechatCommand(parts[0].lowercase(), parts.getOrElse(1) { "" })
        }
        return if (name in local) WechatCommand(name, args) else null
    }

    fun mode(value: String): WechatMode? = when (value.lowercase()) {
        "phone", "mobile", "手机" -> WechatMode.Phone
        "computer", "desktop", "pc", "电脑" -> WechatMode.Computer
        else -> null
    }

    /** Escape reserved local names, e.g. /desktop help -> native /help. */
    fun forwarded(text: String): String? {
        val command = parse(text)?.takeIf { it.name == "desktop" } ?: return null
        val body = command.arguments.removePrefix("/")
        require(body.isNotBlank() && syntax.matches("/$body")) { "用法：/desktop 命令 [参数]，例如 /desktop help" }
        return "/$body"
    }

    val help = """
        Poem 微信命令
        /sessions — 全部手机和电脑会话
        /sessions phone [页码] [搜索词] — 手机会话
        /sessions computer [页码] [搜索词] — 电脑会话
        /switch 序号或完整ID — 继续列表中的会话
        /phone、/computer — 返回该模式上次会话；首次使用显示列表
        /phone ID、/computer ID — 指定会话
        /mode phone|computer — 切换模式
        /status — 当前模式和会话
        /commands [页码] [搜索词] — 电脑原生命令和别名
        电脑模式可直接发送 /model、/goal、/compact 及电脑提供的其他命令。
        /desktop help — 调用与微信管理命令重名的电脑原生命令
        /poem help — 显示本帮助
        切换保留历史；有未完成任务或未送达回复时，请先处理后再切换。
    """.trimIndent()
}
