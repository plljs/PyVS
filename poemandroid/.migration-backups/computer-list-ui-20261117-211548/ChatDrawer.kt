package jensen.poem.ui

import jensen.poem.R
import jensen.poem.i18n.tr
import jensen.poem.ui.components.DirectionalIcon
import androidx.compose.ui.res.stringResource
import androidx.activity.compose.BackHandler
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.TextButton
import androidx.compose.runtime.mutableStateOf
import jensen.poem.chat.DeleteImpact
import jensen.poem.i18n.trPlural
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.rememberDrawerState
import androidx.compose.material3.Text
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import jensen.poem.chat.ConversationSummary
import jensen.poem.settings.Prerequisites
import jensen.poem.ui.components.GlassBlurSupported
import jensen.poem.ui.components.KeyboardDismissArea
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.BlurEffect
import androidx.compose.ui.graphics.TileMode
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.toSize
import jensen.poem.ui.theme.PoemMotion
import jensen.poem.ui.components.PoemLogo
import jensen.poem.ui.components.SegmentedControl
import jensen.poem.computer.Side
import jensen.poem.ui.components.keepsKeyboard
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import jensen.poem.ui.components.cardSurface
import jensen.poem.ui.components.lazyListScrollbar
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemSize
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.launch
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.TextStyle as DateTextStyle
import java.util.Locale
import jensen.poem.i18n.uiLocale

/** 侧栏里的一条对话。[id] 为 null 是还没存进对话列表的当前对话。 */
data class DrawerConversation(
    val id: String?,
    val title: String,
    val subtitle: String,
    val running: Boolean,
    val current: Boolean,
    val enabled: Boolean,
    /** 最后改动的时间(写在标题右边);还没存进对话列表的为空。 */
    val time: String = "",
    /** 置顶了:标题前一个小图钉,长按菜单里是「取消置顶」。 */
    val pinned: Boolean = false,
    /** 在浏览器页上对着一页开始的对话:那个网站(主机名),标题后面一个「网页」小标签;不是为 null。 */
    val site: String? = null,
    /** 从另一个对话分支出来的:标题前一个小分支图标。 */
    val branch: Boolean = false,
    val saved: Boolean = id != null,
    val archived: Boolean = false,
    val archivedAt: Long? = null,
    val searchTarget: ChatTarget? = null,
)

/** 侧栏里的对话分段:进行中、置顶、最近。 */
data class DrawerSections(
    val running: List<DrawerConversation>,
    val recent: List<DrawerConversation>,
    val pinned: List<DrawerConversation> = emptyList(),
)

/** 当前对话在侧栏里的样子:有没有任务在跑、标题、副标题(在做什么)。 */
data class CurrentConversation(val id: String?, val running: Boolean, val title: String, val subtitle: String)

/**
 * 侧栏的三段:「进行中」是当前对话(有任务时)和别的有任务在跑的对话;「置顶」是其余置顶了的对话,最近置顶的在前;
 * 「最近」是剩下的对话,最近改过的在前。每个对话只出现在一段里:置顶的对话有任务在跑时列在进行中(带图钉),跑完回到置顶。
 * [canSwitch] 为假(任务进行中、没开并行)时只有当前对话可点。
 */
fun drawerSections(
    all: List<ConversationSummary>,
    current: CurrentConversation,
    others: List<String>,
    otherTitle: (String) -> String?,
    canSwitch: Boolean,
    now: Long,
    zone: ZoneId = ZoneId.systemDefault(),
): DrawerSections {
    val byId = all.associateBy { it.id }
    fun timeOf(id: String?) = byId[id]?.takeIf { it.updatedAt > 0 }?.let { conversationTime(it.updatedAt, now, zone) }.orEmpty()
    fun pinned(id: String?) = byId[id]?.pinnedAt != null
    val running = buildList {
        if (current.running) add(DrawerConversation(current.id, current.title.ifBlank { tr(R.string.chat_new) }, current.subtitle, true, true, true, time = timeOf(current.id), pinned = pinned(current.id), site = byId[current.id]?.page?.host, branch = byId[current.id]?.branchOf != null, archived = byId[current.id]?.archivedAt != null))
        others.filter { it != current.id }.distinct().forEach { id ->
            val title = (byId[id]?.title ?: otherTitle(id))?.let(ChatCopy::plainTitle)?.ifBlank { null } ?: tr(R.string.drawer_running_task)
            add(DrawerConversation(id, title, tr(R.string.drawer_running), running = true, current = false, enabled = canSwitch, time = timeOf(id), pinned = pinned(id), site = byId[id]?.page?.host, branch = byId[id]?.branchOf != null, archived = byId[id]?.archivedAt != null))
        }
    }
    val runningIds = running.mapNotNull { it.id }.toSet()
    fun entry(s: ConversationSummary): DrawerConversation {
        val isCurrent = s.id == current.id
        return DrawerConversation(s.id, ChatCopy.plainTitle(s.title), "", false, isCurrent, canSwitch || isCurrent, timeOf(s.id), pinned = s.pinnedAt != null,
            site = s.page?.host, branch = s.branchOf != null, saved = true, archived = s.archivedAt != null, archivedAt = s.archivedAt)
    }
    val rest = all.filter { it.id !in runningIds && (it.archivedAt == null || it.id == current.id) }
    val pinnedRows = rest.filter { it.pinnedAt != null }.sortedByDescending { it.pinnedAt }.map(::entry)
    val recent = rest.filter { it.pinnedAt == null }
        .sortedWith(compareByDescending<ConversationSummary> { it.updatedAt == 0L }.thenByDescending { it.updatedAt }).map(::entry)
    return DrawerSections(running, recent, pinnedRows)
}

/** 对话的时间:今天写时刻,昨天写「昨天」,一周内写星期几,今年写几月几日,更早带年份。 */
fun conversationTime(at: Long, now: Long, zone: ZoneId = ZoneId.systemDefault()): String {
    val t = Instant.ofEpochMilli(at).atZone(zone)
    val today = Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
    val day: LocalDate = t.toLocalDate()
    val days = today.toEpochDay() - day.toEpochDay()
    return when {
        days <= 0L -> "%d:%02d".format(t.hour, t.minute)
        days == 1L -> tr(R.string.drawer_yesterday)
        days < 7L -> t.dayOfWeek.getDisplayName(DateTextStyle.SHORT, uiLocale())
        day.year == today.year -> tr(R.string.date_month_day, day.monthValue, day.month.getDisplayName(DateTextStyle.SHORT, uiLocale()), day.dayOfMonth)
        else -> tr(R.string.date_year_month_day, day.year, day.monthValue, day.month.getDisplayName(DateTextStyle.SHORT, uiLocale()), day.dayOfMonth)
    }
}

/** 侧栏顶上 Poem 名字下面那行状态,和它是不是好的(绿点)还是要处理(橙点)。 */
fun readiness(check: Prerequisites.Check): Pair<String, Boolean> = when {
    !check.canStartTask -> tr(R.string.chat_cannot_start) to false
    !check.phoneReady -> tr(R.string.drawer_phone_not_ready) to false
    else -> tr(R.string.all_ready) to true
}

/**
 * 侧栏:从左边滑出、右边圆角。顶部是标志和状态;四个入口;中间是进行中(段标题右边进「后台屏」页)和最近的对话;最底下设置和关于并排。
 * 打开和关上由外面的抽屉管,这里只摆内容,点了什么交给回调。
 */
@Composable
fun ChatDrawer(
    check: Prerequisites.Check,
    sections: DrawerSections,
    canSwitch: Boolean,
    onNew: () -> Unit,
    onPlans: () -> Unit,
    onMemory: () -> Unit,
    onBrowser: () -> Unit,
    onScreens: () -> Unit = {},
    onSettings: () -> Unit,
    onOpen: (DrawerConversation) -> Unit,
    onAbout: () -> Unit = {},
    /** 有新版本:「关于 Poem」带小红点。 */
    aboutDot: Boolean = false,
    /** 长按一条存过的对话:在它原地弹出操作菜单(置顶、改名、删除);带上那一行在窗口里的位置和大小。 */
    onActions: (DrawerConversation, Rect) -> Unit = { _, _ -> },
    /** 手机 / 电脑切换和电脑一侧的列表;为 null 时侧栏和从前完全一样(没有切换)。 */
    computer: ComputerDrawer? = null,
    archivedRows: List<DrawerConversation> = emptyList(),
    query: String = "",
    onQueryChange: ((String) -> Unit)? = null,
    search: DrawerSearch? = null,
    onPersonal: (() -> Unit)? = null,
    onFiles: (() -> Unit)? = null,
    onAccount: (() -> Unit)? = null,
    accountSignedIn: Boolean = false,
    historyLoading: Boolean = false,
    historyFailed: Boolean = false,
    onReloadHistory: () -> Unit = {},
) {
    val c = PoemTheme.colors
    var archivedView by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxHeight().widthIn(max = DrawerWidth).fillMaxWidth()
            .clip(DrawerShape).background(c.bg, DrawerShape)
            .windowInsetsPadding(WindowInsets.statusBars.union(WindowInsets.navigationBars))
            .testTag("drawer"),
    ) {
        val (state, ok) = readiness(check)
        Row(
            Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 14.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            PoemLogo(36.dp, corner = 10.dp)
            Column {
                Text("Poem", style = PoemType.Title, color = c.ink)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    Box(Modifier.size(6.dp).background(if (ok) c.ok else c.warnSolid, CircleShape))
                    Text(state, style = PoemType.Hint, fontWeight = FontWeight.Medium, color = c.ink3)
                }
            }
        }
        onAccount?.let { openAccount ->
            PoemAccountCard(accountSignedIn, openAccount,
                Modifier.padding(horizontal = 16.dp, vertical = 8.dp).testTag("drawer-account"))
        }
        // 手机 / 电脑:选"手机"是下面原来的样子,选"电脑"中间的对话列表换成电脑的
        if (computer != null) {
            SegmentedControl(
                listOf(stringResource(R.string.side_phone), stringResource(R.string.side_computer)),
                selected = if (computer.side == Side.Computer) 1 else 0,
                onSelect = { computer.onSide(if (it == 1) Side.Computer else Side.Phone) },
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                tags = listOf("side-phone", "side-computer"),
            )
        }
        val onComputer = computer != null && computer.side == Side.Computer
        if (onComputer && computer != null) {
            if (onAccount == null) {
                Column(Modifier.padding(horizontal = 12.dp, vertical = 6.dp)) {
                    NavEntry(PoemIcons.Key, stringResource(R.string.account_login_title), onClick = computer.onPair)
                }
            }
            ComputerChatList(computer, Modifier.weight(1f))
        } else {
        var moreOpen by remember { mutableStateOf(false) }
        Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.phone_chats_title), Modifier.weight(1f), style = PoemType.Body, color = c.ink)
            jensen.poem.ui.components.BarIconButton(PoemIcons.New, stringResource(R.string.chat_new), onNew, enabled = canSwitch)
            Box {
                jensen.poem.ui.components.BarIconButton(PoemIcons.More, stringResource(R.string.phone_chats_more), { moreOpen = true })
                androidx.compose.material3.DropdownMenu(expanded = moreOpen, onDismissRequest = { moreOpen = false }) {
                    fun go(action: () -> Unit) { moreOpen = false; action() }
                    if (onPersonal != null) PhoneChatMenuItem(PoemIcons.Heart, stringResource(R.string.drawer_personal)) { go(onPersonal) }
                    if (onFiles != null) PhoneChatMenuItem(PoemIcons.Book, stringResource(R.string.file_library_title)) { go(onFiles) }
                    PhoneChatMenuItem(PoemIcons.Clock, stringResource(R.string.drawer_plans)) { go(onPlans) }
                    PhoneChatMenuItem(PoemIcons.Heart, stringResource(R.string.memory_and_skills)) { go(onMemory) }
                    PhoneChatMenuItem(PoemIcons.Globe, stringResource(R.string.drawer_browser)) { go(onBrowser) }
                    PhoneChatMenuItem(PoemIcons.Refresh, stringResource(R.string.phone_chats_reload)) { go(onReloadHistory) }
                }
            }
        }
        if (onQueryChange != null) DrawerSearchField(query, onQueryChange)
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.phone_chats_count, sections.running.size + sections.pinned.size + sections.recent.size), Modifier.weight(1f).padding(start = 12.dp), style = PoemType.Hint, color = c.ink3)
            TextButton(onClick = { archivedView = !archivedView }, modifier = Modifier.testTag("drawer-archive-toggle")) {
                Text(if (archivedView) stringResource(R.string.drawer_recent) else stringResource(R.string.drawer_archived_count, archivedRows.size))
            }
        }
        // 侧栏关着时列表只剩末尾那一项;打开时对话插在它前面,列表会按原来那一项停在最底下。最上面一项变了就回到顶上
        val list = rememberLazyListState()
        val first = when {
            sections.running.isNotEmpty() -> "h-running"
            sections.pinned.isNotEmpty() -> "h-pinned"
            sections.recent.isNotEmpty() -> "h-recent"
            else -> "end"
        }
        LaunchedEffect(first) { list.scrollToItem(0) }
        LazyColumn(Modifier.fillMaxWidth().weight(1f).lazyListScrollbar(list), state = list) {
            if (historyLoading) item("history-loading") { SearchHint(stringResource(R.string.phone_chats_loading)) }
            if (historyFailed) item("history-failed") {
                TextButton(onClick = onReloadHistory) { Text(stringResource(R.string.phone_chats_load_failed)) }
            }
            if (query.isNotBlank() && search != null) {
                item("h-search") { SectionLabel(stringResource(R.string.drawer_search_results)) }
                if (search.searching) item("searching") { SearchHint(stringResource(R.string.drawer_searching)) }
                if (!search.searching && search.hits.isEmpty()) item("search-empty") { SearchEmpty(query) }
                items(search.hits, key = { "search-${it.id}" }) { ConversationEntry(it, onOpen, onActions) }
                if (search.truncated) item("search-more") { SearchHint(stringResource(R.string.drawer_search_truncated, jensen.poem.chat.ConversationSearch.MAX_HITS)) }
            } else if (archivedView) {
                val groups = archiveGroups(archivedRows, System.currentTimeMillis())
                if (groups.isEmpty()) item("archive-empty") {
                    Text(stringResource(R.string.drawer_archive_empty), Modifier.padding(24.dp), style = PoemType.Hint, color = c.ink3)
                }
                for (group in groups) {
                    item("archive-${group.period}") { SectionLabel(archivePeriodLabel(group.period)) }
                    items(group.rows, key = { "archive-${it.id}" }) { ConversationEntry(it, onOpen, onActions) }
                }
            } else {
            if (!historyLoading && !historyFailed && sections.running.isEmpty() && sections.pinned.isEmpty() && sections.recent.isEmpty()) {
                item("phone-empty") { SearchHint(stringResource(R.string.phone_chats_empty)) }
            }
            if (sections.running.isNotEmpty()) {
                // 「进行中」这一段的右边进「后台屏」页:看每个在跑的任务正在用哪个 App、实时画面
                item("h-running") { RunningLabel(onScreens) }
                items(sections.running, key = { "r-${it.id}" }) { ConversationEntry(it, onOpen, onActions) }
            }
            // 换不了对话时的说明放在第一段存着的对话(置顶或最近)上面
            val busyNote: LazyListScope.() -> Unit = {
                if (!canSwitch) {
                    item("busy") {
                        Text(
                            stringResource(R.string.drawer_busy), Modifier.padding(start = 24.dp, end = 24.dp, bottom = 6.dp),
                            style = PoemType.Hint, color = c.ink3,
                        )
                    }
                }
            }
            if (sections.pinned.isNotEmpty()) {
                item("h-pinned") { SectionLabel(stringResource(R.string.drawer_pinned)) }
                busyNote()
                items(sections.pinned, key = { "p-${it.id}" }) { ConversationEntry(it, onOpen, onActions) }
            }
            if (sections.recent.isNotEmpty()) {
                item("h-recent") { SectionLabel(stringResource(R.string.drawer_recent)) }
                if (sections.pinned.isEmpty()) busyNote()
                items(sections.recent, key = { "c-${it.id}" }) { ConversationEntry(it, onOpen, onActions) }
            }
            }
            item("end") { Box(Modifier.height(12.dp)) }
        }
        }
        // 设置和关于并排固定在侧栏最底下,对话再多也不被挤走:设置靠左,关于靠右,中间留空
        Row(
            Modifier.fillMaxWidth().drawBehind { drawLine(c.hair, Offset(0f, 0f), Offset(size.width, 0f), 0.5.dp.toPx()) }
                .padding(horizontal = 12.dp, vertical = 6.dp).testTag("drawer-footer"),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            NavEntry(PoemIcons.Gear, stringResource(R.string.settings_title), Modifier, onClick = onSettings)
            NavEntry(PoemIcons.Info, AboutCopy.TITLE, Modifier, dot = aboutDot, onClick = onAbout)
        }
    }
}

@Composable
private fun PhoneChatMenuItem(icon: ImageVector, label: String, onClick: () -> Unit) {
    androidx.compose.material3.DropdownMenuItem(
        text = { Text(label, style = PoemType.Body) },
        leadingIcon = { Icon(icon, null, Modifier.size(PoemSize.Icon)) },
        onClick = onClick,
    )
}

@Composable
private fun NavEntry(
    icon: ImageVector, text: String, modifier: Modifier = Modifier.fillMaxWidth(),
    enabled: Boolean = true, dot: Boolean = false, onClick: () -> Unit,
) {
    val c = PoemTheme.colors
    Row(
        modifier.height(46.dp).clip(NavShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .alpha(if (enabled) 1f else 0.4f)
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Icon(icon, null, Modifier.size(PoemSize.Icon), tint = c.ink2)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(text, style = PoemType.Body, color = c.ink, maxLines = 1, softWrap = false)
            if (dot) UpdateDot()
        }
    }
}

/** 「进行中」的段标题,右边一个「后台屏 ›」进后台屏页(只有有任务在跑时才有这一段)。 */
@Composable
private fun RunningLabel(onScreens: () -> Unit) {
    val c = PoemTheme.colors
    Row(Modifier.fillMaxWidth().padding(end = 12.dp), verticalAlignment = Alignment.Bottom) {
        Box(Modifier.weight(1f)) { SectionLabel(stringResource(R.string.drawer_running)) }
        Row(
            Modifier.clip(NavShape).clickable(role = Role.Button, onClick = onScreens)
                .padding(start = 10.dp, end = 6.dp, top = 8.dp, bottom = 4.dp).testTag("drawer-screens"),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(PoemIcons.Screens, null, Modifier.size(14.dp), tint = c.ink3)
            Text(stringResource(R.string.drawer_screens), style = PoemType.Hint, color = c.ink2)
            DirectionalIcon(PoemIcons.Chevron, null, Modifier.size(10.dp), tint = c.ink3)
        }
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(
        text, Modifier.padding(start = 24.dp, end = 24.dp, top = 14.dp, bottom = 6.dp),
        style = SectionText, color = PoemTheme.colors.ink3,
    )
}

/**
 * 一条对话:点开它;长按(带一下振动)在原地弹出它的操作菜单(置顶、改名、删除)。换不了对话时(任务进行中、没开并行)点不开,长按照样能用。
 * 还没存进对话列表的(没有编号)没东西可改,不响应长按。置顶了的标题前有个小图钉。
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ConversationEntry(item: DrawerConversation, onOpen: (DrawerConversation) -> Unit, onActions: (DrawerConversation, Rect) -> Unit) {
    val c = PoemTheme.colors
    val deletable = item.id != null
    val haptic = LocalHapticFeedback.current
    // 这一行在窗口里的位置和大小(不裁掉滚出列表的部分),菜单照它摆出抬起的那一行;只在回调里读,不引起重组
    val bounds = remember { mutableStateOf(Rect.Zero) }
    Column(
        Modifier.padding(horizontal = 12.dp).fillMaxWidth()
            .onGloballyPositioned { bounds.value = Rect(it.positionInWindow(), it.size.toSize()) }
            .then(if (item.current) Modifier.cardSurface(c, NavShape) else Modifier)
            .clip(NavShape)
            .then(
                if (deletable) Modifier.combinedClickable(
                    onClickLabel = null,
                    onLongClickLabel = stringResource(R.string.drawer_actions),
                    // 和系统里长按一样振一下
                    onLongClick = { haptic.performHapticFeedback(HapticFeedbackType.LongPress); onActions(item, bounds.value) },
                    onClick = { if (item.enabled) onOpen(item) },
                ) else Modifier.clickable(enabled = item.enabled, onClick = { onOpen(item) }),
            )
            .testTag("conversation-row")
            .alpha(if (item.enabled) 1f else 0.45f)
            .padding(horizontal = 12.dp, vertical = 9.dp),
    ) {
        ConversationRowContent(item)
    }
}

/** 一条对话里面的东西:进行中的小圆点、图钉、标题、时间,有副标题时下面一行。侧栏里那一行和长按抬起的那一张都用它。 */
@Composable
internal fun ConversationRowContent(item: DrawerConversation) {
    val c = PoemTheme.colors
    Column {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
            if (item.running) Box(Modifier.size(7.dp).background(c.accent, CircleShape))
            if (item.pinned) Icon(PoemIcons.Pin, stringResource(R.string.drawer_pinned_mark), Modifier.size(14.dp).testTag("conversation-pin"), tint = c.ink3)
            if (item.branch) Icon(PoemIcons.Route, stringResource(R.string.chat_branch_origin), Modifier.size(14.dp).testTag("conversation-branch"), tint = c.ink3)
            Text(item.title, Modifier.weight(1f, fill = item.site == null), style = ConversationTitle, color = c.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (item.site != null) {
                Text(
                    PageAskCopy.WEB, Modifier.background(c.accentSoft, RoundedCornerShape(6.dp)).padding(horizontal = 6.dp).testTag("conversation-web"),
                    style = ConversationTag, color = c.accent, maxLines = 1,
                )
                Box(Modifier.weight(1f))
            }
            if (item.time.isNotEmpty()) {
                Text(item.time, Modifier.padding(start = 5.dp).testTag("conversation-time"), style = ConversationTime, color = c.ink3, maxLines = 1, softWrap = false)
            }
        }
        val sub = item.subtitle.ifEmpty { item.site.orEmpty() }
        if (sub.isNotEmpty()) {
            Text(sub, Modifier.padding(top = 2.dp), style = ConversationTime, color = c.ink3, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** 给对话改名:输入框里是现在的标题(整段选中,直接打字就替换);空的存不了,两头空白去掉。 */
@Composable
internal fun RenameConversationDialog(title: String, onSave: (String) -> Unit, onDismiss: () -> Unit) {
    var value by remember(title) { mutableStateOf(TextFieldValue(title, TextRange(0, title.length))) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    val ok = value.text.isNotBlank()
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.drawer_rename_title)) },
        text = {
            KeyboardDismissArea {
                OutlinedTextField(
                    value, { value = it }, Modifier.fillMaxWidth().focusRequester(focus).keepsKeyboard().testTag("rename-conversation-field"),
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { if (ok) onSave(value.text.trim()) }),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onSave(value.text.trim()) }, Modifier.testTag("confirm-rename-conversation"), enabled = ok) {
                Text(stringResource(R.string.save))
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) } },
    )
}

/**
 * 删对话前的确认:写明删的是哪个对话;有任务在跑、绑着定时任务时也写明会停掉、一起删掉。
 * 和别处删东西的确认一样:右边红字「删除」,左边「取消」。
 */
@Composable
internal fun DeleteConversationDialog(title: String, impact: DeleteImpact, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    val body = listOfNotNull(
        stringResource(R.string.drawer_delete_body, title),
        if (impact.runningTask) stringResource(R.string.drawer_delete_running) else null,
        if (impact.schedules > 0) trPlural(R.plurals.drawer_delete_schedules, impact.schedules) else null,
    ).joinToString("\n")
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.drawer_delete_title)) },
        text = { Text(body, Modifier.testTag("delete-conversation-body")) },
        confirmButton = {
            TextButton(onClick = onConfirm, Modifier.testTag("confirm-delete-conversation")) {
                Text(stringResource(R.string.confirm_delete), color = PoemTheme.colors.bad)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) } },
    )
}

internal const val MENU_IN_MS = 200
internal const val MENU_OUT_MS = 140
private val DrawerWidth = 304.dp
private val DrawerShape = RoundedCornerShape(topEnd = 24.dp, bottomEnd = 24.dp)
internal val NavShape = RoundedCornerShape(12.dp)
private val SectionText = TextStyle(fontSize = 12.5.sp, lineHeight = 17.sp, fontWeight = FontWeight.Medium)
private val ConversationTitle = TextStyle(fontSize = 14.5.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium)
private val ConversationTime = TextStyle(fontSize = 12.5.sp, lineHeight = 17.sp)
private val ConversationTag = TextStyle(fontSize = 10.5.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium)

/**
 * 对话页和它的侧栏:左上角菜单从左边滑出侧栏,外面一层遮罩;点遮罩、往左滑、按返回都关上。
 * 侧栏打开时才去读对话列表。进了别的页面再回来,侧栏是关着的。[content] 拿到「打开侧栏」放到菜单按钮上。
 */
@Composable
fun ChatWithDrawer(
    vm: ChatViewModel,
    check: Prerequisites.Check,
    reduceMotion: Boolean,
    conversations: () -> List<ConversationSummary>,
    /** 存储里改过的对话(见 `ConversationStore.changes`);侧栏开着时别处存进来的对话也当场列出。 */
    conversationChanges: Flow<String> = emptyFlow(),
    /** 对话起好的标题;当前对话还没存进列表时(任务刚开始)也能叫出名字。 */
    conversationTitle: (String) -> String? = { null },
    search: jensen.poem.chat.ConversationSearch? = null,
    onPlans: () -> Unit,
    onMemory: () -> Unit,
    onBrowser: () -> Unit,
    onScreens: () -> Unit = {},
    onSettings: () -> Unit,
    onAbout: () -> Unit = {},
    /** 有新版本:侧栏「关于 Poem」带小红点。 */
    updateAvailable: Boolean = false,
    /** 从侧栏进去的页面刚退回来:当场打开侧栏,回到进去之前的样子。 */
    reopen: Boolean = false,
    onReopened: () -> Unit = {},
    /** 手机 / 电脑切换和电脑一侧的列表;为 null 时侧栏和从前完全一样。 */
    computer: ComputerDrawer? = null,
    onPersonal: (() -> Unit)? = null,
    onFiles: (() -> Unit)? = null,
    onRegularChat: () -> Unit = {},
    resetKey: Int = 0,
    onAccount: (() -> Unit)? = null,
    accountSignedIn: Boolean = false,
    content: @Composable (openDrawer: () -> Unit) -> Unit,
) {
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    LaunchedEffect(resetKey) { if (resetKey != 0) drawer.snapTo(DrawerValue.Closed) }
    LaunchedEffect(reopen) {
        if (reopen) {
            drawer.snapTo(DrawerValue.Open)
            onReopened()
        }
    }
    val ui by vm.ui.collectAsState()
    val others by vm.otherRunning.collectAsState()
    val phoneDrafts by vm.draftConversations.collectAsState()
    fun close(then: () -> Unit = {}) {
        scope.launch {
            if (reduceMotion) drawer.snapTo(DrawerValue.Closed) else drawer.close()
        }
        then()
    }
    /** 去别的页面:先当场关上侧栏,回来时就是关着的。 */
    fun leave(go: () -> Unit) {
        scope.launch { drawer.snapTo(DrawerValue.Closed) }
        go()
    }
    val open = drawer.targetValue == DrawerValue.Open || drawer.isOpen
    // 返回先关闭侧栏；侧栏已关闭时才把应用退到后台。
    // 对话页里面板、画中画等自己的返回在内层,先于这里处理
    val activity = LocalContext.current.findActivity()
    val context = LocalContext.current
    BackHandler {
        if (open) close() else activity?.moveTaskToBack(true)
    }
    var revision by remember { mutableIntStateOf(0) }
    LaunchedEffect(conversationChanges) { conversationChanges.collect { revision++ } }
    var history by remember { mutableStateOf<List<ConversationSummary>>(emptyList()) }
    var historyLoading by remember { mutableStateOf(false) }
    var historyFailed by remember { mutableStateOf(false) }
    LaunchedEffect(open, revision) {
        if (!open) return@LaunchedEffect
        historyLoading = true; historyFailed = false
        try { history = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { conversations() } }
        catch (e: kotlinx.coroutines.CancellationException) { throw e }
        catch (_: Exception) { historyFailed = true }
        finally { historyLoading = false }
    }
    val deleted by vm.deleted.collectAsState()
    var query by remember { mutableStateOf("") }
    var searchView by remember { mutableStateOf<DrawerSearch?>(null) }
    LaunchedEffect(open, search) {
        if (!open) { query = ""; searchView = null; search?.clear() }
    }
    /** 长按了的那条和它在窗口里的位置;菜单开着(收起的动画放完才清掉)。 */
    var acting by remember { mutableStateOf<Pair<DrawerConversation, Rect>?>(null) }
    /** 菜单出现的进度:0 是没有,1 是完全出来;关了动画时直接到位。 */
    val lift = remember { Animatable(0f) }
    LaunchedEffect(acting) {
        if (acting != null) {
            if (reduceMotion) lift.snapTo(1f) else lift.animateTo(1f, tween(MENU_IN_MS, easing = PoemMotion.Decelerate))
        }
    }
    /** 收起菜单:倒着放一遍出现的动画,放完再清掉;[then] 当场做(改名、删除的弹窗不用等菜单收完)。 */
    fun closeMenu(then: () -> Unit = {}) {
        then()
        scope.launch {
            if (reduceMotion) lift.snapTo(0f) else lift.animateTo(0f, tween(MENU_OUT_MS, easing = PoemMotion.Decelerate))
            acting = null
        }
    }
    /** 正在改名的那条。 */
    var renaming by remember { mutableStateOf<DrawerConversation?>(null) }
    /** 要删的那条和删它会连带什么;确认弹窗开着。 */
    var confirming by remember { mutableStateOf<Pair<DrawerConversation, DeleteImpact>?>(null) }
    val menuOpen = acting != null
    Box(Modifier.fillMaxSize()) {
        ModalNavigationDrawer(
            // 菜单开着时后面整屏(对话页和侧栏)模糊(安卓 12 起;更早的只变暗),无障碍也只读菜单
            modifier = if (!menuOpen) Modifier else Modifier
                .then(
                    if (GlassBlurSupported) Modifier.graphicsLayer {
                        val r = MenuBlur.toPx() * lift.value
                        renderEffect = if (r >= 0.5f) BlurEffect(r, r, TileMode.Clamp) else null
                    } else Modifier,
                )
                .clearAndSetSemantics {},
            drawerContent = {
                // 只在打开时读盘;每次打开、开着时存储里有对话改过都重读一次
                val all = remember(history, phoneDrafts) { vm.withDrafts(history) }
                val stored = remember(open, revision, ui.conversationId) { if (open) ui.conversationId?.let(conversationTitle) else null }
                val last = ui.exchanges.lastOrNull()
                val running = vm.busy()
                val current = CurrentConversation(
                    ui.conversationId, running,
                    stored ?: ChatCopy.title(ui.exchanges),
                    if (running) ChatCopy.subtitle(last, last?.let(vm::livePlace))?.first.orEmpty() else "",
                )
                val canSwitch = vm.canSwitch()
                val candidates = remember(all, deleted) { all.filter { it.id !in deleted }.map { it.copy(title = ChatCopy.plainTitle(it.title)) } }
                LaunchedEffect(open, query, revision, candidates, search, canSwitch) {
                    val q = query.trim()
                    val engine = search
                    if (!open || q.isEmpty() || engine == null) { searchView = null; return@LaunchedEffect }
                    fun rows(hits: List<jensen.poem.chat.ConversationHit>) = hits.mapNotNull { hit ->
                        candidates.firstOrNull { it.id == hit.id }?.let { summary ->
                            DrawerConversation(summary.id, summary.title, hit.snippet.orEmpty(),
                                summary.id in others || summary.id == current.id && current.running,
                                summary.id == current.id, canSwitch || summary.id == current.id,
                                archived = summary.archivedAt != null, archivedAt = summary.archivedAt, searchTarget = hit.target)
                        }
                    }
                    searchView = DrawerSearch(rows(engine.titleMatches(q, candidates)), searching = true)
                    kotlinx.coroutines.delay(150)
                    val result = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { engine.search(q, candidates) }
                    searchView = DrawerSearch(rows(result.hits), searching = false, truncated = result.truncated)
                }
                // 删掉的对话当场不列,不等后台删完
                val sections = remember(all, current, others, canSwitch, deleted) {
                    drawerSections(all.filter { it.id !in deleted }, current, others.filter { it !in deleted }, vm::runningGoal, canSwitch, System.currentTimeMillis())
                }
                ChatDrawer(
                    check, sections, canSwitch,
                    historyLoading = historyLoading,
                    historyFailed = historyFailed,
                    onReloadHistory = { revision++ },
                    query = query,
                    onQueryChange = if (search != null) ({ query = it }) else null,
                    search = searchView,
                    archivedRows = all.filter { it.id !in deleted && it.archivedAt != null }.map { summary ->
                        DrawerConversation(summary.id, ChatCopy.plainTitle(summary.title), archivedAgo(summary.archivedAt!!, System.currentTimeMillis()),
                            running = false, current = summary.id == current.id, enabled = canSwitch || summary.id == current.id,
                            archived = true, archivedAt = summary.archivedAt)
                    },
                    onNew = {
                        try { if (vm.createConversation() != null) close { onRegularChat() } }
                        catch (_: Exception) { android.widget.Toast.makeText(context, R.string.phone_chats_create_failed, android.widget.Toast.LENGTH_SHORT).show() }
                    },
                    onPersonal = onPersonal?.let { go -> { leave(go) } },
                    onFiles = onFiles?.let { go -> { leave(go) } },
                    onPlans = { leave(onPlans) },
                    onMemory = { leave(onMemory) },
                    onSettings = { leave(onSettings) },
                    onAccount = onAccount?.let { go -> { leave(go) } },
                    accountSignedIn = accountSignedIn,
                    onBrowser = { leave(onBrowser) },
                    onScreens = { leave(onScreens) },
                    onAbout = { leave(onAbout) },
                    aboutDot = updateAvailable,
                    // 点电脑里的一条会话:先收侧栏,再交给外面去打开(配对同理,是另一个页面,所以当场关侧栏)
                    computer = computer?.let { c ->
                        ComputerDrawer(
                            c.hub, c.side, c.onSide,
                            onPair = { leave(c.onPair) },
                            onOpen = { item -> close { c.onOpen(item) } },
                            openAgentId = c.openAgentId,
                        )
                    },
                    onActions = { item, bounds -> if (item.id != null) acting = item to bounds },
                    onOpen = { item ->
                        close {
                            val id = item.id
                            when {
                                id != null && item.searchTarget != null -> vm.openConversationAt(id, item.searchTarget)
                                id == null || id == ui.conversationId -> Unit
                                item.running -> vm.switchTo(id)
                                else -> vm.openConversation(id)
                            }
                            if (id != null) onRegularChat()
                        }
                    },
                )
            },
            drawerState = drawer,
            // 对话页上从左往右划拉出侧栏(拖着跟手);能左右滚的内容(宽表格、代码块等)先自己滚。
            // 从左边缘往里滑是系统的返回手势,上面的返回处理同样是打开侧栏
            gesturesEnabled = true,
            scrimColor = PoemTheme.colors.floatShadow.copy(alpha = 0.28f),
        ) {
            content { scope.launch { if (reduceMotion) drawer.snapTo(DrawerValue.Open) else drawer.open() } }
        }
        acting?.let { (item, bounds) ->
            val id = item.id ?: return@let
            ConversationMenu(
                item, bounds, progress = { lift.value },
                onPin = { closeMenu { vm.setPinned(id, !item.pinned) } },
                onArchive = { closeMenu { vm.archiveConversation(id) } },
                onUnarchive = { closeMenu { vm.unarchiveConversation(id) } },
                onRename = { closeMenu { renaming = item } },
                onTerminal = {
                    closeMenu { jensen.poem.ui.terminal.TerminalLauncher.open(context, id, item.title) }
                },
                onExport = {
                    closeMenu {
                        val turns = jensen.poem.chat.ConversationStore.shared(context).turns(id)
                        val body = buildString {
                            appendLine(item.title)
                            appendLine()
                            turns.forEach { turn ->
                                appendLine("你：${turn.userText}")
                                appendLine("Poem：${turn.outcome}")
                                appendLine()
                            }
                        }
                        val send = android.content.Intent(android.content.Intent.ACTION_SEND)
                            .setType("text/plain").putExtra(android.content.Intent.EXTRA_TEXT, body)
                        context.startActivity(android.content.Intent.createChooser(send, item.title))
                    }
                },
                onDelete = { closeMenu { confirming = item to vm.deleteImpact(id) } },
                onDismiss = { closeMenu() },
            )
        }
    }
    renaming?.let { item ->
        RenameConversationDialog(
            item.title,
            onSave = { t ->
                renaming = null
                item.id?.let { vm.renameConversation(it, t) }
            },
            onDismiss = { renaming = null },
        )
    }
    confirming?.let { (item, impact) ->
        DeleteConversationDialog(
            item.title, impact,
            onConfirm = {
                confirming = null
                item.id?.let(vm::deleteConversation)
            },
            onDismiss = { confirming = null },
        )
    }
}
