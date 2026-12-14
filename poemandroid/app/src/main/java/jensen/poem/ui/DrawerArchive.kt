package jensen.poem.ui

import jensen.poem.R
import jensen.poem.chat.ConversationSummary
import jensen.poem.i18n.tr
import jensen.poem.i18n.trPlural
import java.time.DayOfWeek
import java.time.Instant
import java.time.ZoneId
import java.time.temporal.TemporalAdjusters
import jensen.poem.chat.ui.SearchArchiveFilter
import jensen.poem.chat.ui.DrawerSections
import jensen.poem.chat.ui.DrawerConversation
import jensen.poem.chat.ui.ChatCopy

enum class ArchivePeriod { ThisWeek, ThisMonth, Earlier }
data class ArchiveGroup(val period: ArchivePeriod, val rows: List<DrawerConversation>)

fun drawerSelectableIds(sections: DrawerSections, archived: List<DrawerConversation>, archivedView: Boolean): Set<String> =
    (if (archivedView) archived else sections.running + sections.pinned + sections.recent).mapNotNull { it.id }.toSet()

fun drawerSearchCandidates(all: List<ConversationSummary>, deleted: Set<String>, filter: SearchArchiveFilter): List<ConversationSummary> =
    all.filter { it.id !in deleted && when (filter) {
        SearchArchiveFilter.All -> true
        SearchArchiveFilter.Active -> it.archivedAt == null
        SearchArchiveFilter.Archived -> it.archivedAt != null
    } }.map { it.copy(title = ChatCopy.plainTitle(it.title)) }

fun archiveGroups(rows: List<DrawerConversation>, now: Long, zone: ZoneId = ZoneId.systemDefault()): List<ArchiveGroup> {
    val today = Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
    val week = today.with(TemporalAdjusters.previousOrSame(DayOfWeek.MONDAY))
    val month = today.withDayOfMonth(1)
    val grouped = rows.sortedByDescending { it.archivedAt ?: Long.MIN_VALUE }.groupBy { row ->
        val date = row.archivedAt?.let { Instant.ofEpochMilli(it).atZone(zone).toLocalDate() }
        when {
            date == null -> ArchivePeriod.Earlier
            !date.isBefore(week) -> ArchivePeriod.ThisWeek
            !date.isBefore(month) -> ArchivePeriod.ThisMonth
            else -> ArchivePeriod.Earlier
        }
    }
    return ArchivePeriod.entries.mapNotNull { period -> grouped[period]?.let { ArchiveGroup(period, it) } }
}

fun archivePeriodLabel(period: ArchivePeriod): String = tr(when (period) {
    ArchivePeriod.ThisWeek -> R.string.drawer_archive_this_week
    ArchivePeriod.ThisMonth -> R.string.drawer_archive_this_month
    ArchivePeriod.Earlier -> R.string.drawer_archive_earlier
})

fun archivedAgo(at: Long, now: Long, zone: ZoneId = ZoneId.systemDefault()): String {
    val days = (Instant.ofEpochMilli(now).atZone(zone).toLocalDate().toEpochDay() -
        Instant.ofEpochMilli(at).atZone(zone).toLocalDate().toEpochDay()).coerceAtLeast(0).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
    return if (days == 0) tr(R.string.drawer_archived_today) else trPlural(R.plurals.drawer_archived_days_ago, days)
}

fun canSwipeArchive(row: DrawerConversation) = row.id != null && row.saved && !row.running && !row.archived
