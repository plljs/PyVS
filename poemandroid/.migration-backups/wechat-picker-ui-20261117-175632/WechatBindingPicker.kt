package jensen.poem.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import jensen.poem.chat.CurrentChat
import jensen.poem.ui.components.PoemDialog
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import jensen.poem.wechat.WechatBinding
import jensen.poem.wechat.WechatMode
import jensen.poem.wechat.WechatRuntime
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Selection is a draft. Cancellation never changes the live binding. */
@Composable
internal fun WechatBindingPicker(
    runtime: WechatRuntime,
    currentComputerId: String?,
    onDismiss: () -> Unit,
    onSelected: (WechatBinding) -> Unit,
) {
    val saved by runtime.binding.collectAsState()
    var mode by remember { mutableStateOf(saved?.mode ?: WechatMode.Phone) }
    val currentPhone = remember { (runtime.conversations.currentChat() as? CurrentChat.Open)?.id }
    var selected by remember { mutableStateOf(saved?.conversationId) }
    var createNew by remember { mutableStateOf(false) }
    var choices by remember { mutableStateOf<List<Pair<String, String>>>(emptyList()) }
    var nextCursor by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var search by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    val current = if (mode == WechatMode.Phone) currentPhone else currentComputerId

    suspend fun load(cursor: String? = null) {
        busy = true
        error = null
        val requestedMode = mode
        try {
            val page = withContext(Dispatchers.IO) {
                if (requestedMode == WechatMode.Phone) runtime.conversations.list(includeArchived = true).map { it.id to it.title } to null
                else runtime.computers.wechatChats(cursor).let { (items, next) -> items.map { it.agentId to it.title } to next }
            }
            if (mode == requestedMode) {
                choices = (if (cursor == null) page.first else choices + page.first).distinctBy { it.first }
                nextCursor = page.second
            }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { if (mode == requestedMode) error = e.message ?: "读取会话失败，请重试" }
        finally { if (mode == requestedMode) busy = false }
    }

    LaunchedEffect(mode) { choices = emptyList(); nextCursor = null; load() }
    PoemDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text("选择微信绑定会话") },
        text = {
            Column(Modifier.heightIn(max = 480.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("微信消息将持续进入所选会话，保留原有历史。切换屏幕不会改变绑定。")
                Row {
                    WechatMode.entries.forEach { option ->
                        FilterChip(selected = mode == option, enabled = !busy,
                            onClick = {
                                mode = option
                                selected = saved?.takeIf { it.mode == option }?.conversationId
                                createNew = false
                                search = ""
                            }, label = { Text(if (option == WechatMode.Phone) "手机模式" else "电脑模式") },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = PoemTheme.colors.accentSoft,
                                selectedLabelColor = PoemTheme.colors.accent,
                                labelColor = PoemTheme.colors.ink2),
                            modifier = Modifier.padding(end = 8.dp))
                    }
                }
                Text(if (mode == WechatMode.Phone) "在本机执行，使用手机会话的上下文和模型。" else "通过 Poem 登录账号连接电脑，在电脑原会话中执行；需要电脑在线。")
                if (saved?.mode == mode) {
                    TextButton(enabled = !busy, onClick = { selected = saved?.conversationId; createNew = false }) {
                        Text("${if (!createNew && selected == saved?.conversationId) "✓ " else ""}继续已绑定：${saved?.title}")
                    }
                }
                if (current != null) {
                    TextButton(enabled = !busy, onClick = { selected = current; createNew = false }) {
                        Text("${if (!createNew && selected == current) "✓ " else ""}继续当前会话：${choices.firstOrNull { it.first == current }?.second ?: current.take(12)}")
                    }
                }
                TextButton(enabled = !busy, onClick = { createNew = true; selected = null }) {
                    Text("${if (createNew) "✓ " else ""}新建一个会话")
                }
                OutlinedTextField(search, { search = it }, label = { Text("选择已有会话 / 搜索已加载会话") },
                    singleLine = true, enabled = !busy, modifier = Modifier.fillMaxWidth())
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 200.dp)) {
                    items(choices.filter { it.second.contains(search, ignoreCase = true) }, key = { it.first }) { (id, title) ->
                        TextButton(enabled = !busy, onClick = { selected = id; createNew = false }, modifier = Modifier.fillMaxWidth()) {
                            Column(Modifier.fillMaxWidth()) {
                                Text("${if (!createNew && selected == id) "✓ " else ""}$title", maxLines = 2)
                                Text("会话 ${id.take(12)}", style = PoemType.Caption, color = PoemTheme.colors.ink2)
                            }
                        }
                    }
                }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (!busy && choices.isEmpty() && error == null) Text("暂无已保存会话，可以选择新建会话。")
                if (nextCursor != null && !busy) TextButton(onClick = { scope.launch { load(nextCursor) } }) { Text("加载更多会话") }
                error?.let {
                    Text(it, color = MaterialTheme.colorScheme.error)
                    TextButton(enabled = !busy, onClick = { scope.launch { load() } }) { Text("重新加载") }
                }
                Text("新建会话不会删除旧聊天；继续会话不会复制或覆盖聊天记录。")
            }
        },
        confirmButton = {
            TextButton(enabled = !busy && (createNew || selected != null), onClick = {
                busy = true
                error = null
                val selectedMode = mode
                val identity = runtime.computers.modelAccountKey()
                scope.launch {
                    try {
                        val target = withContext(Dispatchers.IO) {
                            val id = if (createNew) {
                                if (selectedMode == WechatMode.Phone) runtime.conversations.newConversation()
                                else checkNotNull(runtime.computers.newComputerChat()) { "电脑未返回新会话，请刷新列表后重试" }
                            } else checkNotNull(selected)
                            val title = if (createNew) "微信新会话" else choices.firstOrNull { it.first == id }?.second
                                ?: saved?.takeIf { it.mode == selectedMode && it.conversationId == id }?.title ?: "当前会话"
                            val draft = WechatBinding(selectedMode, id, title,
                                if (selectedMode == WechatMode.Computer) identity else null,
                                allowEmpty = selectedMode == WechatMode.Phone && (createNew || id == currentPhone))
                            runtime.prepareBinding(draft)
                        }
                        onSelected(target)
                    } catch (e: CancellationException) { throw e }
                    catch (e: Exception) { error = e.message ?: "无法绑定此会话，原绑定未改变" }
                    finally { busy = false }
                }
            }) { Text("使用此会话") }
        },
        dismissButton = { TextButton(enabled = !busy, onClick = onDismiss) { Text("取消") } },
    )
}
