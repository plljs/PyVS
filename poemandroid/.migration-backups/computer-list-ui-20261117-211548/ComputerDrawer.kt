package jensen.poem.ui

import androidx.compose.animation.core.animateFloat
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.collectAsState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.computer.ComputerList
import jensen.poem.computer.Side
import jensen.poem.happy.link.ComputerChatItem
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.lazyListScrollbar
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType

/**
 * 侧栏里和电脑有关的全部:选了哪一侧、切换、配对入口、打开某个电脑会话。
 * 数据都来自 [hub];抽屉只管把它们摆出来,点了什么交给这里的回调。
 */
class ComputerDrawer(
    val hub: ComputerHub,
    val side: Side,
    /** 选"手机"或"电脑"。 */
    val onSide: (Side) -> Unit,
    /** 开始配对(侧栏的"配对另一台电脑"和没配对时的按钮)。 */
    val onPair: () -> Unit,
    /** 打开电脑上的某个会话。 */
    val onOpen: (ComputerChatItem) -> Unit,
    /** 此刻打开着的电脑会话(高亮用);没有为 null。 */
    val openAgentId: String? = null,
)

@Composable
private fun MenuLabel(text: String) {
    Text(text, Modifier.padding(horizontal = 16.dp, vertical = 6.dp), style = PoemType.Hint, color = PoemTheme.colors.ink3)
}

@Composable
private fun MenuChoice(text: String, selected: Boolean, onClick: () -> Unit) {
    androidx.compose.material3.DropdownMenuItem(
        text = { Text((if (selected) "✓ " else "    ") + text, style = PoemType.Body, color = if (selected) PoemTheme.colors.accent else PoemTheme.colors.ink) },
        onClick = onClick,
    )
}

/** 列表头:左边是标题,右边是刷新按钮(刷新中转圈且不可再点)。 */
@Composable
private fun ListHeader(refreshing: Boolean, onRefresh: () -> Unit) {
    val c = PoemTheme.colors
    val spin = androidx.compose.animation.core.rememberInfiniteTransition(label = "refreshSpin")
    val angle by spin.animateFloat(
        0f, 360f,
        androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(900, easing = androidx.compose.animation.core.LinearEasing)),
        label = "angle",
    )
    val label = stringResource(R.string.computer_refresh)
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.side_computer), Modifier.weight(1f), style = PoemType.Hint, color = c.ink3)
        Box(
            Modifier.size(40.dp).clip(CircleShape)
                .clickable(enabled = !refreshing, onClickLabel = label, role = Role.Button, onClick = onRefresh)
                .testTag("computer-refresh"),
            contentAlignment = Alignment.Center,
        ) {
            androidx.compose.material3.Icon(
                jensen.poem.ui.theme.PoemIcons.Refresh, label,
                Modifier.size(20.dp).then(if (refreshing) Modifier.graphicsLayer { rotationZ = angle } else Modifier),
                tint = if (refreshing) c.accent else c.ink2,
            )
        }
    }
}

/** 电脑一侧的对话列表:没配对时请人配对,连不上时说在重连,有列表就像手机一侧那样一行一条。 */
@Composable
internal fun ComputerChatList(computer: ComputerDrawer, modifier: Modifier = Modifier) {
    val c = PoemTheme.colors
    val list by computer.hub.list.collectAsState()
    val presence by computer.hub.presence.collectAsState()
    val online = presence == jensen.poem.happy.link.ComputerLink.Online
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    var acting by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<ComputerChatItem?>(null) }
    var renaming by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<ComputerChatItem?>(null) }
    var deleting by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<ComputerChatItem?>(null) }
    var failure by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<String?>(null) }
    fun run(block: suspend () -> Unit) {
        scope.launch {
            try { block() } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (e: Exception) { failure = e.message ?: e.javaClass.simpleName }
        }
    }
    var pickingDir by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    fun newChat(dir: String?) = run {
        computer.hub.newComputerChat(dir)?.let { id -> computer.onOpen(ComputerChatItem(id, "", isBot = false, working = false, needsYou = false, updatedAt = 0L)) }
    }
    val refreshing by computer.hub.refreshing.collectAsState()
    var filter by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(ComputerFilter()) }
    var menuOpen by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    androidx.compose.runtime.LaunchedEffect(filter.query, filter.sort, filter.status) {
        kotlinx.coroutines.delay(300)
        computer.hub.filterComputerList(filter.query.trim(), filter.sort.name.lowercase(), filter.status == ComputerStatus.Active)
    }
    val gToday = stringResource(R.string.computer_group_today)
    val gYesterday = stringResource(R.string.computer_group_yesterday)
    val gWeek = stringResource(R.string.computer_group_week)
    val gOlder = stringResource(R.string.computer_group_older)
    val labels = ComputerChats.Labels(
        date = { k -> when (k) { "today" -> gToday; "yesterday" -> gYesterday; "week" -> gWeek; else -> gOlder } },
        noProject = stringResource(R.string.computer_group_no_project),
    )
    Column(modifier.fillMaxWidth()) {
    // 固定的头部:不论当前是列表、离线还是重连中,都能手动刷新
    ListHeader(refreshing = refreshing, onRefresh = { computer.hub.manualRefresh() })
    if (!online && list is ComputerList.Ready)
        Text(stringResource(R.string.computer_presence_offline), Modifier.padding(horizontal = 16.dp, vertical = 6.dp), style = PoemType.Hint, color = c.ink3)
    if (list is ComputerList.Ready || computer.hub.hasRelay) {
        PoemButton(
            stringResource(R.string.computer_chat_new), { pickingDir = true },
            Modifier.padding(horizontal = 12.dp, vertical = 6.dp).fillMaxWidth().testTag("computer-new-chat"),
            size = jensen.poem.ui.components.ButtonSize.Medium,
            enabled = online,
        )
        Row(Modifier.padding(horizontal = 12.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.weight(1f)) {
                jensen.poem.ui.components.SearchField(filter.query, { filter = filter.copy(query = it) }, stringResource(R.string.computer_search_hint), Modifier.testTag("computer-search"))
            }
            Box {
                val filtered = filter.group != ComputerGroup.None || filter.sort != ComputerSort.Recent || filter.status != ComputerStatus.All
                Box(
                    Modifier.size(40.dp).clip(CircleShape).background(if (filtered) c.accentSoft else c.fill)
                        .clickable(role = Role.Button, onClickLabel = stringResource(R.string.computer_filter)) { menuOpen = true }.testTag("computer-filter"),
                    contentAlignment = Alignment.Center,
                ) {
                    Text("⇅", style = PoemType.Body, color = if (filtered) c.accent else c.ink2)
                }
                androidx.compose.material3.DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                    MenuLabel(stringResource(R.string.computer_group_by))
                    for ((g, r) in listOf(
                        ComputerGroup.None to R.string.computer_group_none, ComputerGroup.Date to R.string.computer_group_date, ComputerGroup.Project to R.string.computer_group_project,
                    )) MenuChoice(stringResource(r), filter.group == g) { filter = filter.copy(group = g) }
                    MenuLabel(stringResource(R.string.computer_sort_by))
                    for ((s, r) in listOf(
                        ComputerSort.Recent to R.string.computer_sort_recent, ComputerSort.Oldest to R.string.computer_sort_oldest, ComputerSort.Name to R.string.computer_sort_name,
                    )) MenuChoice(stringResource(r), filter.sort == s) { filter = filter.copy(sort = s) }
                    MenuLabel(stringResource(R.string.computer_show))
                    MenuChoice(stringResource(R.string.computer_show_all), filter.status == ComputerStatus.All) { filter = filter.copy(status = ComputerStatus.All) }
                    MenuChoice(stringResource(R.string.computer_show_active), filter.status == ComputerStatus.Active) { filter = filter.copy(status = ComputerStatus.Active) }
                }
            }
        }
    }
    Box(Modifier.fillMaxWidth().weight(1f, fill = false).testTag("computer-list")) {
        when (val state = list) {
            ComputerList.NotPaired -> Notice(
                stringResource(R.string.computer_not_paired_title), stringResource(R.string.account_login_body),
                stringResource(R.string.account_login_title), computer.onPair,
            )
            ComputerList.Revoked -> Notice(
                stringResource(R.string.computer_not_paired_title), stringResource(R.string.computer_revoked),
                stringResource(R.string.account_login_title), computer.onPair,
            )
            ComputerList.Loading -> Text(stringResource(R.string.computer_reconnecting), Modifier.padding(24.dp), style = PoemType.Hint, color = c.ink3)
            ComputerList.Offline -> Text(stringResource(R.string.computer_presence_offline) + "\n" + stringResource(R.string.computer_presence_note), Modifier.padding(24.dp), style = PoemType.Hint, color = c.ink3)
            is ComputerList.Ready -> {
                val sections = ComputerChats.apply(state.items, filter, computer.openAgentId, labels = labels)
                if (sections.all { it.items.isEmpty() }) {
                    val searching = filter.query.isNotBlank() || filter.status != ComputerStatus.All
                    Text(stringResource(if (searching) R.string.computer_filter_empty else R.string.computer_empty), Modifier.padding(24.dp), style = PoemType.Hint, color = c.ink3)
                }
                Column {
                    val scroll = rememberLazyListState()
                    LazyColumn(Modifier.fillMaxWidth().lazyListScrollbar(scroll), state = scroll) {
                        for (section in sections) {
                            if (section.label.isNotEmpty()) item("h-${section.key}") {
                                Text(
                                    "${section.label} · ${section.items.size}", Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 4.dp),
                                    style = PoemType.Hint, color = c.ink3, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                )
                            }
                            items(section.items, key = { "${section.key}/${it.agentId}" }) { item ->
                                ComputerChatRow(item, item.agentId == computer.openAgentId, onClick = { computer.onOpen(item) }, onLongClick = { if (online) acting = item })
                            }
                        }
                        state.failure?.let { why -> item("page-failure") { Text(why, Modifier.padding(16.dp), style = PoemType.Hint, color = c.bad) } }
                        if (state.hasMore) item("load-more") {
                            PoemButton(stringResource(R.string.computer_load_more_sessions), { computer.hub.loadMoreComputerChats() },
                                Modifier.fillMaxWidth().padding(12.dp).testTag("computer-load-more"), enabled = !state.loadingMore && online,
                                kind = jensen.poem.ui.components.ButtonKind.Tonal, size = jensen.poem.ui.components.ButtonSize.Small)
                        }
                        item("end") { Box(Modifier.height(12.dp)) }
                    }
                }
            }
        }
    }
    }

    if (pickingDir) {
        NewChatDialog(computer.hub, onPick = { dir -> pickingDir = false; newChat(dir) }, onDismiss = { pickingDir = false })
    }

    acting?.let { item ->
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { acting = null },
            title = { Text(item.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
            text = {
                Column {
                    for ((label, action) in listOf<Pair<Int, () -> Unit>>(
                        R.string.computer_chat_rename to { renaming = item },
                        R.string.computer_chat_fork to { run { computer.hub.forkComputerChat(item.agentId) } },
                        R.string.computer_chat_delete to { deleting = item },
                    )) {
                        Text(
                            stringResource(label),
                            Modifier.fillMaxWidth().clickable { acting = null; action() }.padding(vertical = 12.dp),
                            style = PoemType.Body, color = c.ink,
                        )
                    }
                }
            },
            confirmButton = {},
            dismissButton = { androidx.compose.material3.TextButton(onClick = { acting = null }) { Text(stringResource(R.string.computer_cancel)) } },
        )
    }
    renaming?.let { item ->
        var text by androidx.compose.runtime.remember(item.agentId) { androidx.compose.runtime.mutableStateOf(item.title) }
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { renaming = null },
            title = { Text(stringResource(R.string.computer_chat_rename_title)) },
            text = { androidx.compose.material3.OutlinedTextField(value = text, onValueChange = { text = it }, singleLine = true) },
            confirmButton = {
                androidx.compose.material3.TextButton(onClick = {
                    renaming = null
                    if (text.isNotBlank()) run { computer.hub.renameComputerChat(item.agentId, text.trim()) }
                }) { Text(stringResource(R.string.computer_confirm)) }
            },
            dismissButton = { androidx.compose.material3.TextButton(onClick = { renaming = null }) { Text(stringResource(R.string.computer_cancel)) } },
        )
    }
    deleting?.let { item ->
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { deleting = null },
            text = { Text(stringResource(R.string.computer_chat_delete_confirm)) },
            confirmButton = { androidx.compose.material3.TextButton(onClick = { deleting = null; run { computer.hub.deleteComputerChat(item.agentId) } }) { Text(stringResource(R.string.computer_confirm)) } },
            dismissButton = { androidx.compose.material3.TextButton(onClick = { deleting = null }) { Text(stringResource(R.string.computer_cancel)) } },
        )
    }
    failure?.let { why ->
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { failure = null },
            text = { Text(stringResource(R.string.computer_chat_action_failed, why)) },
            confirmButton = { androidx.compose.material3.TextButton(onClick = { failure = null }) { Text(stringResource(R.string.computer_confirm)) } },
        )
    }
}

@Composable
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
private fun ComputerChatRow(item: ComputerChatItem, current: Boolean, onClick: () -> Unit, onLongClick: () -> Unit) {
    val c = PoemTheme.colors
    Row(
        Modifier.padding(horizontal = 12.dp).fillMaxWidth()
            .then(if (current) Modifier.background(c.fill, NavRowShape) else Modifier)
            .clip(NavRowShape).combinedClickable(role = Role.Button, onClick = onClick, onLongClick = onLongClick).testTag("computer-chat-row")
            .padding(horizontal = 12.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // 在跑是蓝点,要你回答是橙点(和手机一侧"进行中""要你处理"同一套颜色)
        when {
            item.needsYou -> Box(Modifier.size(7.dp).background(c.warnSolid, CircleShape))
            item.working -> Box(Modifier.size(7.dp).background(c.accent, CircleShape))
        }
        Column(Modifier.weight(1f)) {
            Text(item.title, style = PoemType.Body, color = c.ink, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val sub = when {
                item.needsYou -> stringResource(R.string.computer_needs_you)
                item.working -> stringResource(R.string.computer_working)
                else -> ""
            }
            if (sub.isNotEmpty()) Text(sub, Modifier.padding(top = 2.dp), style = PoemType.Hint, color = c.ink3, maxLines = 1)
        }
    }
}

@Composable
private fun Notice(title: String, body: String, button: String, onClick: () -> Unit) {
    val c = PoemTheme.colors
    Column(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, style = PoemType.BodyStrong, color = c.ink)
        Text(body, style = PoemType.Hint, color = c.ink3)
        PoemButton(button, onClick, Modifier.padding(top = 6.dp).fillMaxWidth(), size = jensen.poem.ui.components.ButtonSize.Medium)
    }
}

private val NavRowShape = androidx.compose.foundation.shape.RoundedCornerShape(14.dp)
