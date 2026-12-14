package jensen.poem.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import jensen.poem.chat.CurrentChat
import jensen.poem.ui.components.PageBackground
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.TopBar
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import jensen.poem.wechat.WechatBinding
import jensen.poem.wechat.WechatMode
import jensen.poem.wechat.WechatRuntime
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

private data class BindingChoice(val id: String, val title: String, val updatedAt: Long = 0, val detail: String = "")

private enum class BindingSort(val label: String, val wire: String) {
    Recent("最近更新", "recent"), Oldest("最早更新", "oldest"), Name("会话名称", "name"),
}

private data class BindingListRequest(val mode: WechatMode, val query: String, val sort: BindingSort, val revision: Int)

/** Selection is a draft. Filtering and cancellation never change the live binding. */
@Composable
internal fun WechatBindingScreen(
    runtime: WechatRuntime,
    currentComputerId: String?,
    onBack: () -> Unit,
    onSelected: (WechatBinding) -> Unit,
) {
    val saved by runtime.binding.collectAsState()
    var mode by remember { mutableStateOf(saved?.mode ?: WechatMode.Phone) }
    val currentPhone = remember { (runtime.conversations.currentChat() as? CurrentChat.Open)?.id }
    var selected by remember { mutableStateOf(saved?.let { BindingChoice(it.conversationId, it.title) }) }
    var createNew by remember { mutableStateOf(false) }
    var choices by remember { mutableStateOf<List<BindingChoice>>(emptyList()) }
    var nextCursor by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var loadingMore by remember { mutableStateOf(false) }
    var submitting by remember { mutableStateOf(false) }
    var listError by remember { mutableStateOf<String?>(null) }
    var submitError by remember { mutableStateOf<String?>(null) }
    var search by remember { mutableStateOf("") }
    var sort by remember { mutableStateOf(BindingSort.Recent) }
    var sortExpanded by remember { mutableStateOf(false) }
    var revision by remember { mutableIntStateOf(0) }
    var moreJob by remember { mutableStateOf<Job?>(null) }
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    val c = PoemTheme.colors
    val current = if (mode == WechatMode.Phone) currentPhone else currentComputerId
    val request = BindingListRequest(mode, search.trim(), sort, revision)
    // Ignore slow responses for a previous mode, filter or sort, including load-more requests.
    val latestRequest by rememberUpdatedState(request)
    val dateFormat = remember { DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm").withZone(ZoneId.systemDefault()) }

    fun choose(choice: BindingChoice?, new: Boolean = false) {
        selected = choice
        createNew = new
        submitError = null
    }

    suspend fun load(key: BindingListRequest, cursor: String? = null) {
        if (key != latestRequest) return
        if (cursor == null) loading = true else loadingMore = true
        listError = null
        try {
            val (page, next) = withContext(Dispatchers.IO) {
                if (key.mode == WechatMode.Phone) {
                    runtime.conversations.list(includeArchived = true)
                        .filter { key.query.isEmpty() || it.title.contains(key.query, true) || it.id.contains(key.query, true) }
                        .map { BindingChoice(it.id, it.title, it.updatedAt, if (it.archivedAt != null) "已归档" else "") } to null
                } else {
                    runtime.computers.wechatChats(cursor, key.query, key.sort.wire).let { (items, next) ->
                        items.filter { key.query.isEmpty() || it.title.contains(key.query, true) || it.workDir.contains(key.query, true) }
                            .map { BindingChoice(it.agentId, it.title, it.updatedAt, it.workDir) } to next
                    }
                }
            }
            if (key == latestRequest) {
                val all = (if (cursor == null) page else choices + page).distinctBy { it.id }
                choices = when (key.sort) {
                    BindingSort.Recent -> all.sortedWith(compareByDescending<BindingChoice> { it.updatedAt }.thenByDescending { it.id })
                    BindingSort.Oldest -> all.sortedWith(compareBy<BindingChoice> { it.updatedAt }.thenBy { it.id })
                    BindingSort.Name -> all.sortedWith(compareBy<BindingChoice> { it.title }.thenBy { it.id })
                }
                nextCursor = next
                // Retain selection across filtering, but refresh its metadata when it appears again.
                selected?.let { old -> choices.firstOrNull { it.id == old.id }?.let { selected = it } }
            }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { if (key == latestRequest) listError = e.message ?: "读取会话失败，请重试" }
        finally { if (key == latestRequest) { loading = false; loadingMore = false } }
    }

    LaunchedEffect(request) {
        moreJob?.cancel()
        choices = emptyList()
        nextCursor = null
        listError = null
        loading = true
        loadingMore = false
        listState.scrollToItem(0)
        if (request.mode == WechatMode.Computer && request.query.isNotEmpty()) delay(350)
        load(request)
    }

    val keyboardOpen = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val keyboard = LocalSoftwareKeyboardController.current
    val focus = LocalFocusManager.current
    BackHandler { if (!submitting) onBack() }

    PageBackground {
        Column(Modifier.fillMaxSize().navigationBarsPadding().imePadding()) {
            TopBar("选择绑定会话", PoemIcons.Back, { if (!submitting) onBack() }, "返回微信设置", right = {
                IconButton(
                    enabled = !submitting,
                    onClick = { choose(null, new = true); keyboard?.hide(); focus.clearFocus() },
                    modifier = Modifier.semantics { stateDescription = if (createNew) "已选择新建会话" else "尚未选择新建会话" },
                ) {
                    Icon(PoemIcons.New, "新建会话", tint = if (createNew) c.accent else c.ink)
                }
            })
            Column(Modifier.fillMaxWidth().weight(1f).padding(horizontal = 16.dp).padding(bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    WechatMode.entries.forEach { option ->
                        FilterChip(selected = mode == option, enabled = !submitting,
                            onClick = {
                                if (mode != option) {
                                    mode = option
                                    choose(saved?.takeIf { it.mode == option }?.let { BindingChoice(it.conversationId, it.title) })
                                    search = ""
                                }
                            }, label = { Text(if (option == WechatMode.Phone) "手机模式" else "电脑模式") },
                            colors = FilterChipDefaults.filterChipColors(selectedContainerColor = c.accentSoft, selectedLabelColor = c.accent, labelColor = c.ink2))
                    }
                }
                if (!keyboardOpen) {
                    Text(if (mode == WechatMode.Phone) "在手机会话中执行，保留原有聊天记录。" else "在电脑原会话中执行，需要电脑在线。", style = PoemType.Caption)
                    if (current != null || saved?.mode == mode) {
                        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (current != null) {
                                FilterChip(selected = !createNew && selected?.id == current, enabled = !submitting,
                                    onClick = { choose(choices.firstOrNull { it.id == current } ?: BindingChoice(current, "当前会话")) }, label = { Text("继续当前") },
                                    colors = FilterChipDefaults.filterChipColors(selectedContainerColor = c.accentSoft, selectedLabelColor = c.accent))
                            }
                            saved?.takeIf { it.mode == mode }?.let { binding ->
                                FilterChip(selected = !createNew && selected?.id == binding.conversationId, enabled = !submitting,
                                    onClick = { choose(BindingChoice(binding.conversationId, binding.title)) }, label = { Text("已绑定会话") },
                                    colors = FilterChipDefaults.filterChipColors(selectedContainerColor = c.accentSoft, selectedLabelColor = c.accent))
                            }
                        }
                    }
                }
                OutlinedTextField(value = search, onValueChange = { search = it },
                    placeholder = { Text(if (mode == WechatMode.Phone) "搜索会话名称或编号" else "搜索电脑会话名称或目录", style = PoemType.Caption) },
                    leadingIcon = { Icon(PoemIcons.Search, null, Modifier.size(18.dp)) },
                    trailingIcon = if (search.isNotEmpty()) ({
                        IconButton(onClick = { search = "" }, enabled = !submitting) { Icon(PoemIcons.Close, "清除搜索", Modifier.size(18.dp)) }
                    }) else null,
                    singleLine = true, enabled = !submitting, shape = RoundedCornerShape(14.dp),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { keyboard?.hide(); focus.clearFocus() }),
                    colors = OutlinedTextFieldDefaults.colors(focusedBorderColor = c.accent, cursorColor = c.accent), modifier = Modifier.fillMaxWidth())
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(if (loading) "正在查找会话…" else "${if (request.query.isEmpty()) "会话列表" else "搜索结果"} · ${choices.size}${if (nextCursor != null) "+" else ""}",
                        modifier = Modifier.weight(1f), style = PoemType.Caption)
                    Box {
                        TextButton(enabled = !submitting, onClick = { sortExpanded = true }) { Text("${sort.label} ▾", color = c.accent, style = PoemType.Caption) }
                        DropdownMenu(expanded = sortExpanded, onDismissRequest = { sortExpanded = false }) {
                            BindingSort.entries.forEach { option ->
                                DropdownMenuItem(text = { Text(option.label, color = if (option == sort) c.accent else c.ink) },
                                    onClick = { sort = option; sortExpanded = false })
                            }
                        }
                    }
                    IconButton(enabled = !loading && !loadingMore && !submitting, onClick = { revision++ }, modifier = Modifier.size(40.dp)) {
                        Icon(PoemIcons.Refresh, "刷新会话", Modifier.size(18.dp), tint = c.ink2)
                    }
                }
                Surface(shape = RoundedCornerShape(14.dp), border = BorderStroke(1.dp, c.edge), color = c.fill,
                    modifier = Modifier.fillMaxWidth().weight(1f)) {
                    LazyColumn(state = listState, modifier = Modifier.fillMaxSize().selectableGroup(), contentPadding = PaddingValues(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        if (loading) item { LinearProgressIndicator(Modifier.fillMaxWidth().padding(12.dp), color = c.accent) }
                        items(choices, key = { it.id }) { choice ->
                            val checked = !createNew && selected?.id == choice.id
                            Surface(color = if (checked) c.accentSoft else c.fill, shape = RoundedCornerShape(10.dp)) {
                                Row(Modifier.fillMaxWidth().selectable(selected = checked, enabled = !submitting, role = Role.RadioButton,
                                    onClick = { choose(choice) }).padding(horizontal = 8.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                                    RadioButton(selected = checked, onClick = null, enabled = !submitting,
                                        colors = RadioButtonDefaults.colors(selectedColor = c.accent), modifier = Modifier.padding(end = 8.dp))
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                        Text(choice.title.ifBlank { "未命名会话" }, maxLines = 2, overflow = TextOverflow.Ellipsis, color = if (checked) c.accent else c.ink)
                                        Text(if (choice.updatedAt > 0) "更新于 ${dateFormat.format(Instant.ofEpochMilli(choice.updatedAt))}" else "更新时间未知", style = PoemType.Caption, color = c.ink2)
                                        Text("${choice.id.take(12)}${if (choice.id == current) " · 当前" else ""}${if (saved?.mode == mode && saved?.conversationId == choice.id) " · 已绑定" else ""}",
                                            style = PoemType.Caption, color = c.ink2, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        if (choice.detail.isNotBlank()) Text(choice.detail, style = PoemType.Caption, color = c.ink2, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                            }
                        }
                        if (!loading && choices.isEmpty() && listError == null) item {
                            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(if (request.query.isEmpty()) "暂无已保存会话" else "没有找到匹配的会话", color = c.ink)
                                Text(if (request.query.isEmpty()) "点击右上角的新建图标，创建会话。" else "换个关键词试试，或清除搜索。", style = PoemType.Caption)
                            }
                        }
                        listError?.let { message -> item {
                            Column(Modifier.padding(12.dp)) {
                                Text(message, style = PoemType.Caption, color = c.bad)
                                TextButton(enabled = !loading && !loadingMore && !submitting,
                                    onClick = { moreJob = scope.launch { load(request, nextCursor) } }) { Text("重试加载", color = c.accent) }
                            }
                        } }
                        if (loadingMore) item { LinearProgressIndicator(Modifier.fillMaxWidth().padding(12.dp), color = c.accent) }
                        else if (nextCursor != null && listError == null) item {
                            TextButton(enabled = !submitting && !loading, modifier = Modifier.fillMaxWidth(),
                                onClick = { if (!loadingMore) moreJob = scope.launch { load(request, nextCursor) } }) { Text("加载更多会话", color = c.accent) }
                        }
                    }
                }
                Text(if (createNew) "已选：新建${if (mode == WechatMode.Phone) "手机" else "电脑"}会话 · 原会话保留" else selected?.let { "已选：${it.title} · ${it.id.take(12)}" } ?: "请选择会话，或点击右上角图标新建", style = PoemType.Caption,
                    color = if (createNew || selected != null) c.accent else c.ink2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                submitError?.let { Text(it, style = PoemType.Caption, color = c.bad) }
                PoemButton(
                    text = if (submitting) "正在准备…" else if (createNew) "新建并使用" else "使用此会话",
                    modifier = Modifier.fillMaxWidth(),
                    enabled = !submitting && (createNew || selected != null), onClick = {
                        submitting = true
                        submitError = null
                        val selectedMode = mode
                        val selectedChoice = selected
                        val selectedNew = createNew
                        val identity = runtime.computers.modelAccountKey()
                        scope.launch {
                            try {
                                val target = withContext(Dispatchers.IO) {
                                    val id = if (selectedNew) {
                                        if (selectedMode == WechatMode.Phone) runtime.conversations.newConversation()
                                        else checkNotNull(runtime.computers.newComputerChat()) { "电脑未返回新会话，请刷新列表后重试" }
                                    } else checkNotNull(selectedChoice).id
                                    val title = if (selectedNew) "微信新会话" else checkNotNull(selectedChoice).title
                                    runtime.prepareBinding(WechatBinding(selectedMode, id, title,
                                        if (selectedMode == WechatMode.Computer) identity else null,
                                        allowEmpty = selectedMode == WechatMode.Phone && (selectedNew || id == currentPhone)))
                                }
                                onSelected(target)
                            } catch (e: CancellationException) { throw e }
                            catch (e: Exception) { submitError = e.message ?: "无法绑定此会话，原绑定未改变" }
                            finally { submitting = false }
                        }
                })
            }
        }
    }
}
