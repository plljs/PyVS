package jensen.poem.ui

import jensen.poem.happy.link.ComputerChatItem
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** 电脑会话列表怎么排:最近更新在前,或按名称。 */
enum class ComputerSort { Recent, Oldest, Name }

/** 怎么分组:不分、按日期(今天/昨天/近 7 天/更早)、按项目(工作目录)。 */
enum class ComputerGroup { None, Date, Project }

/** 只看哪些:全部、进行中(在跑或等你处理)。 */
enum class ComputerStatus { All, Active }

data class ComputerFilter(
    val query: String = "",
    val sort: ComputerSort = ComputerSort.Recent,
    val group: ComputerGroup = ComputerGroup.None,
    val status: ComputerStatus = ComputerStatus.All,
)

/** 一组:[key] 稳定标识,[label] 是分组标题(空 = 不显示标题),[items] 组内已排好序。 */
data class ComputerSection(val key: String, val label: String, val items: List<ComputerChatItem>)

object ComputerChats {
    /** 项目名:工作目录的最后一段(Windows 和 Unix 路径都认);没有工作目录归到空串。 */
    fun projectOf(item: ComputerChatItem): String {
        val dir = item.workDir.trim().trimEnd('\\', '/')
        if (dir.isEmpty()) return ""
        return dir.substringAfterLast('\\').substringAfterLast('/').ifEmpty { dir }
    }

    /**
     * 刚建的空会话(没发过话)不进列表:新建对话有独立按钮,列表里不该再冒出一个叫「新对话」的空项。
     * 电脑端没给条数(-1)的旧版本一律保留;当前正打开的会话也保留,免得点进去就从列表里消失。
     */
    fun visible(items: List<ComputerChatItem>, openId: String?): List<ComputerChatItem> =
        items.filter { it.messageCount != 0 || it.agentId == openId || it.working || it.needsYou }

    fun apply(
        items: List<ComputerChatItem>, f: ComputerFilter, openId: String?,
        today: LocalDate = LocalDate.now(), zone: ZoneId = ZoneId.systemDefault(),
        labels: Labels,
    ): List<ComputerSection> {
        val q = f.query.trim().lowercase()
        var list = visible(items, openId)
        if (q.isNotEmpty()) list = list.filter { it.title.lowercase().contains(q) || it.workDir.lowercase().contains(q) }
        if (f.status == ComputerStatus.Active) list = list.filter { it.working || it.needsYou }
        list = when (f.sort) {
            ComputerSort.Recent -> list.sortedByDescending { it.updatedAt }
            ComputerSort.Oldest -> list.sortedBy { it.updatedAt }
            ComputerSort.Name -> list.sortedBy { it.title.lowercase() }
        }
        return when (f.group) {
            ComputerGroup.None -> listOf(ComputerSection("all", "", list))
            ComputerGroup.Date -> {
                val order = listOf("today", "yesterday", "week", "older")
                list.groupBy { bucket(it.updatedAt, today, zone) }
                    .toList().sortedBy { order.indexOf(it.first) }
                    .map { (k, v) -> ComputerSection("d-$k", labels.date(k), v) }
            }
            ComputerGroup.Project -> list.groupBy { projectOf(it) }
                .toList()
                // 项目按组内最新一条的时间排;没有项目的放最后
                .sortedWith(compareBy<Pair<String, List<ComputerChatItem>>> { it.first.isEmpty() }.thenByDescending { p -> p.second.maxOf { it.updatedAt } })
                .map { (k, v) -> ComputerSection("p-$k", k.ifEmpty { labels.noProject }, v) }
        }
    }

    private fun bucket(updatedAt: Long, today: LocalDate, zone: ZoneId): String {
        if (updatedAt <= 0) return "older"
        val day = Instant.ofEpochMilli(updatedAt).atZone(zone).toLocalDate()
        val days = java.time.temporal.ChronoUnit.DAYS.between(day, today)
        return when {
            days <= 0 -> "today"
            days == 1L -> "yesterday"
            days < 7 -> "week"
            else -> "older"
        }
    }

    /** 分组标题的文案,由界面按语言传入,这里不碰资源。 */
    class Labels(val date: (String) -> String, val noProject: String)
}
