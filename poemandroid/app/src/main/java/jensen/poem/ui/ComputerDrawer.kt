package jensen.poem.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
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
import jensen.poem.ui.components.BarIconButton
import jensen.poem.ui.components.cardSurface
import jensen.poem.ui.components.lazyListScrollbar
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import jensen.poem.chat.ui.conversationTime
import jensen.poem.chat.ui.SectionLabel
import jensen.poem.chat.ui.NavShape
import jensen.poem.chat.ui.DrawerSearchField
import jensen.poem.chat.ui.DrawerConversation
import jensen.poem.chat.ui.ConversationRowContent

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
    val ready = list as? ComputerList.Ready
    val sections = ready?.let { ComputerChats.apply(it.items, filter, computer.openAgentId, labels = labels) }.orEmpty()
    val filtered = filter.group != ComputerGroup.None || filter.sort != ComputerSort.Recent || filter.status != ComputerStatus.All
    Column(modifier.fillMaxWidth()) {
    ComputerPicker(computer.hub)
    DrawerChatHeader(stringResource(R.string.computer_chats_title), { pickingDir = true }, online,
        newLabel = stringResource(R.string.computer_chat_new)) {
            Box(Modifier.testTag("computer-filter")) {
                BarIconButton(PoemIcons.More, stringResource(R.string.phone_chats_more), { menuOpen = true }, badge = filtered)
                androidx.compose.material3.DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                    androidx.compose.material3.DropdownMenuItem(
                        text = { Text(stringResource(R.string.computer_refresh), style = PoemType.Body) },
                        leadingIcon = { androidx.compose.material3.Icon(PoemIcons.Refresh, null, Modifier.size(22.dp)) },
                        enabled = !refreshing,
                        modifier = Modifier.testTag("computer-refresh"),
                        onClick = { menuOpen = false; computer.hub.manualRefresh() },
                    )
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
    if (ready != null || computer.hub.hasRelay)
        DrawerSearchField(filter.query, { filter = filter.copy(query = it) }, fieldTag = "computer-search")
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 24.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(stringResource(if (ready?.hasMore == true) R.string.computer_chats_loaded_count else R.string.phone_chats_count, sections.sumOf { it.items.size }),
            Modifier.weight(1f), style = PoemType.Hint, color = c.ink3)
        Box(Modifier.size(6.dp).background(if (online) c.ok else c.warnSolid, CircleShape))
        Text(stringResource(when {
            refreshing -> R.string.computer_chats_refreshing
            online -> R.string.computer_chats_online
            else -> R.string.computer_presence_offline
        }), style = PoemType.Hint, color = c.ink3)
        Text(stringResource(R.string.computer_refresh),
            Modifier.clickable(enabled = !refreshing) { computer.hub.manualRefresh() }.padding(start = 6.dp, top = 8.dp, bottom = 8.dp).testTag("computer-check"),
            style = PoemType.Hint, color = if (refreshing) c.ink3 else c.accent)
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
                Column {
                    val scroll = rememberLazyListState()
                    LazyColumn(Modifier.fillMaxWidth().lazyListScrollbar(scroll), state = scroll) {
                        if (sections.all { it.items.isEmpty() }) item("empty") {
                            val searching = filter.query.isNotBlank() || filter.status != ComputerStatus.All
                            Text(stringResource(if (searching) R.string.computer_filter_empty else R.string.computer_empty), Modifier.padding(24.dp), style = PoemType.Hint, color = c.ink3)
                        }
                        for (section in sections.filter { it.items.isNotEmpty() }) {
                            item("h-${section.key}") {
                                SectionLabel(section.label.ifEmpty { stringResource(when {
                                    filter.query.isNotBlank() || filter.status != ComputerStatus.All -> R.string.drawer_search_results
                                    filter.sort == ComputerSort.Recent -> R.string.drawer_recent
                                    else -> R.string.computer_show_all
                                }) })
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
    Column(
        Modifier.padding(horizontal = 12.dp).fillMaxWidth()
            .then(if (current) Modifier.cardSurface(c, NavShape) else Modifier)
            .clip(NavShape).combinedClickable(role = Role.Button, onClick = onClick, onLongClick = onLongClick).testTag("computer-chat-row")
            .padding(horizontal = 12.dp, vertical = 9.dp),
    ) {
        ConversationRowContent(
            DrawerConversation(item.agentId, item.title.ifBlank { stringResource(R.string.chat_new) }, when {
                item.needsYou -> stringResource(R.string.computer_needs_you)
                item.working -> stringResource(R.string.computer_working)
                else -> ""
            }, running = item.working, current = current, enabled = true,
                time = if (item.updatedAt > 0L) conversationTime(item.updatedAt, System.currentTimeMillis()) else ""),
        )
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



/** 电脑列表:账号下有多台电脑时,点选要查看/控制的那一台;其会话列表随之切换。 */
@Composable
private fun ComputerPicker(hub: jensen.poem.computer.ComputerHub) {
    val computers by hub.relayComputers.collectAsState()
    val selected by hub.selectedComputer.collectAsState()
    if (computers.isEmpty()) return
    val c = PoemTheme.colors
    var open by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    val current = computers.firstOrNull { it.key == selected }
    Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).testTag("computer-picker")) {
        androidx.compose.foundation.layout.Row(
            Modifier.fillMaxWidth().clickable(enabled = computers.size > 1) { open = true }.padding(vertical = 8.dp),
            verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
        ) {
            Text(if (current?.online == true) "● " else "○ ", style = PoemType.Body, color = if (current?.online == true) c.accent else c.ink)
            Text(current?.host ?: "—", style = PoemType.Body, color = c.ink, modifier = Modifier.weight(1f))
            if (computers.size > 1) Text("${computers.size} ▾", style = PoemType.Body, color = c.ink)
        }
        androidx.compose.material3.DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            for (item in computers) androidx.compose.material3.DropdownMenuItem(
                text = { Text((if (item.online) "● " else "○ ") + item.host + (if (item.key == selected) "  ✓" else ""), style = PoemType.Body, color = if (item.key == selected) c.accent else c.ink) },
                onClick = { open = false; hub.selectRelayComputer(item.key) },
            )
        }
    }
}

@Composable
internal fun DrawerChatHeader(
    title: String,
    onNew: () -> Unit,
    newEnabled: Boolean,
    newLabel: String = stringResource(R.string.chat_new),
    actions: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit,
) {
    androidx.compose.foundation.layout.Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 4.dp),
        verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
    ) {
        Text(title, Modifier.weight(1f), style = PoemType.Body, color = PoemTheme.colors.ink)
        BarIconButton(PoemIcons.New, newLabel, onNew, enabled = newEnabled)
        actions()
    }
}
