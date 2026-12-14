package jensen.poem.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import jensen.poem.chat.ui.AnswerText

/** 子 agent 的一条记录(role: user / assistant / system / event)。 */
private data class TranscriptMessage(val role: String, val text: String)

private data class Transcript(val messages: List<TranscriptMessage>, val warnings: List<String>, val truncated: Boolean)

private const val SUBAGENT_MESSAGE_MAX_BYTES = 32768

/** 字段可能缺失、为 null 或不是字符串:统一当作缺失(null)。 */
private fun JsonElement?.str(): String? =
    (this as? JsonPrimitive)?.takeIf { it !is JsonNull }?.contentOrNull

private suspend fun fetchSubagents(hub: ComputerHub, chatId: String): List<SubagentItem> {
    val r = hub.callComputer("subagent.list", buildJsonObject { put("id", JsonPrimitive(chatId)) })
    return parseSubagents(r)
}

private suspend fun refreshAgent(hub: ComputerHub, chatId: String, agentId: String): SubagentItem =
    fetchSubagents(hub, chatId).firstOrNull { it.id == agentId }
        ?: error("worker not found in parent session")

private suspend fun fetchTranscript(hub: ComputerHub, chatId: String, agentId: String): Transcript {
    val r = hub.callComputer("subagent.transcript", buildJsonObject {
        put("id", JsonPrimitive(chatId))
        put("agentId", JsonPrimitive(agentId))
    })
    val messages = (r["messages"] as? JsonArray).orEmpty().mapNotNull { el ->
        val o = el as? JsonObject ?: return@mapNotNull null
        TranscriptMessage(o["role"].str().orEmpty(), o["text"].str().orEmpty())
    }
    val warnings = (r["warnings"] as? JsonArray).orEmpty().mapNotNull { it.str() }
    val truncated = (r["truncated"] as? JsonPrimitive)?.contentOrNull == "true"
    return Transcript(messages, warnings, truncated)
}

/**
 * 当前电脑对话里的子 agent:详情每 2 秒观察状态，运行或状态变化时更新聊天记录。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SubagentSheet(hub: ComputerHub, chatId: String, onDismiss: () -> Unit) {
    val c = PoemTheme.colors
    var selected by remember(chatId) { mutableStateOf<SubagentItem?>(null) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = c.surface,
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(bottom = 24.dp)) {
            val agent = selected
            if (agent == null) SubagentList(hub, chatId, onOpen = { selected = it })
            else androidx.compose.runtime.key(chatId, agent.id) {
                SubagentDetail(hub, chatId, agent, onBack = { selected = null })
            }
        }
    }
}

@Composable
private fun SubagentList(hub: ComputerHub, chatId: String, onOpen: (SubagentItem) -> Unit) {
    val c = PoemTheme.colors
    var items by remember { mutableStateOf<List<SubagentItem>>(emptyList()) }
    var loading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    var reload by remember { mutableStateOf(0) }
    LaunchedEffect(chatId, reload) {
        loading = true
        error = null
        try {
            items = fetchSubagents(hub, chatId)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message ?: e.javaClass.simpleName
        }
        loading = false
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.computer_subagents_title), Modifier.weight(1f).padding(bottom = 10.dp), style = PoemType.Title, color = c.ink)
        TextButton(onClick = { reload++ }) { Text(stringResource(R.string.computer_subagent_refresh), color = c.accent) }
    }
    Column(Modifier.fillMaxWidth().heightIn(max = 560.dp).verticalScroll(rememberScrollState())) {
        when {
            loading -> Text(stringResource(R.string.computer_file_loading), style = PoemType.Body, color = c.ink3)
            error != null -> Text(error.orEmpty(), style = PoemType.Body, color = c.bad)
            items.isEmpty() -> Text(stringResource(R.string.computer_subagent_empty), style = PoemType.Body, color = c.ink3)
            else -> items.forEach { item ->
                Column(Modifier.fillMaxWidth().clickable { onOpen(item) }.padding(vertical = 10.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            item.name, Modifier.weight(1f), style = PoemType.Body, color = c.ink,
                            maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                        if (item.status.isNotEmpty()) Text(
                            item.status,
                            Modifier.padding(start = 8.dp),
                            style = PoemType.Hint,
                            color = when {
                                item.error != null -> c.bad
                                item.status == "running" -> c.accent
                                else -> c.ink3
                            },
                            maxLines = 1,
                        )
                    }
                    item.currentTask?.let {
                        Text(it, Modifier.padding(top = 2.dp), style = PoemType.Hint, color = c.ink3, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
    }
}

@Composable
private fun SubagentDetail(hub: ComputerHub, chatId: String, agent: SubagentItem, onBack: () -> Unit) {
    val c = PoemTheme.colors
    var transcript by remember(agent.id) { mutableStateOf<Transcript?>(null) }
    var loading by remember(agent.id) { mutableStateOf(true) }
    var error by remember(agent.id) { mutableStateOf<String?>(null) }
    var liveAgent by remember(agent.id) { mutableStateOf(agent) }
    val liveStatus = liveAgent.status
    var draft by remember(agent.id) { mutableStateOf("") }
    var draftRevision by remember(agent.id) { mutableStateOf(0L) }
    var busy by remember(agent.id) { mutableStateOf(false) }
    var actionError by remember(agent.id) { mutableStateOf<String?>(null) }
    // 操作开始时使旧读取失效；请求结束后再观察服务器接受的状态。
    var kick by remember(agent.id) { mutableStateOf(0) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(agent.id, chatId, kick, busy) {
        if (busy) return@LaunchedEffect
        val epoch = kick
        pollSubagentDetail(
            initial = liveAgent,
            readAgent = { refreshAgent(hub, chatId, agent.id) },
            readTranscript = { fetchTranscript(hub, chatId, agent.id) },
            isCurrent = { !busy && kick == epoch },
            onAgent = { liveAgent = it },
            onTranscript = { transcript = it },
            onError = { error = it?.let { e -> e.message ?: e.javaClass.simpleName }; loading = false },
        )
    }

    /** 调一次子 agent 控制接口;成功则执行 [onSuccess],失败显示电脑返回的错误原文;之后重新读状态并重启轮询。 */
    fun act(method: String, extra: JsonObject, onSuccess: () -> Unit = {}) {
        if (busy) return
        busy = true
        kick++
        actionError = null
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            try {
                currentCoroutineContext().ensureActive()
                hub.callComputer(method, buildJsonObject {
                    put("sessionId", JsonPrimitive(chatId))
                    put("workerId", JsonPrimitive(agent.id))
                    extra.forEach { (k, v) -> put(k, v) }
                })
                currentCoroutineContext().ensureActive()
                // 清理已发送草稿不依赖之后的状态读取是否成功。
                onSuccess()
                val refreshed = refreshAgent(hub, chatId, agent.id)
                currentCoroutineContext().ensureActive()
                liveAgent = refreshed
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                actionError = e.message?.ifBlank { null } ?: e.javaClass.simpleName
            } finally {
                busy = false
            }
        }
    }

    val emptyMessageText = stringResource(R.string.computer_subagent_message_empty)
    val tooLongMessageText = stringResource(R.string.computer_subagent_message_too_long)
    val canMessage = SubagentControls.canMessage(liveStatus)
    val canStop = SubagentControls.canStop(liveStatus)
    val canResume = SubagentControls.canResume(liveStatus)
    val canInterrupt = SubagentControls.canInterrupt(liveAgent)

    fun send() {
        if (busy || !canMessage) return
        val text = draft.trim()
        val revision = draftRevision
        when {
            text.isEmpty() -> actionError = emptyMessageText
            text.toByteArray(Charsets.UTF_8).size > SUBAGENT_MESSAGE_MAX_BYTES -> actionError = tooLongMessageText
            else -> act("subagent.continue", JsonObject(mapOf("message" to JsonPrimitive(text)))) {
                if (draftRevision == revision) draft = ""
            }
        }
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        TextButton(onClick = onBack) { Text(stringResource(R.string.computer_subagent_back), color = c.accent) }
        Text(
            agent.name, Modifier.weight(1f).padding(start = 4.dp), style = PoemType.Title, color = c.ink,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        if (liveStatus.isNotEmpty()) Text(liveStatus, Modifier.padding(start = 8.dp), style = PoemType.Hint, color = if (liveStatus == "running") c.accent else c.ink3)
    }
    Column(Modifier.fillMaxWidth().padding(top = 10.dp).heightIn(max = 560.dp).verticalScroll(rememberScrollState())) {
        val t = transcript
        when {
            loading && t == null -> Text(stringResource(R.string.computer_file_loading), style = PoemType.Body, color = c.ink3)
            error != null && t == null -> Text(error.orEmpty(), style = PoemType.Body, color = c.bad)
            t != null -> {
                t.messages.forEach { m ->
                    Text(
                        when (m.role) {
                            "user" -> stringResource(R.string.computer_subagent_role_user)
                            "assistant" -> stringResource(R.string.computer_subagent_role_assistant)
                            else -> m.role
                        },
                        Modifier.padding(top = 10.dp, bottom = 4.dp), style = PoemType.Hint, color = c.ink3,
                    )
                    if (m.role == "assistant") MarkdownText(m.text, AnswerText.copy(color = c.ink), Modifier.fillMaxWidth())
                    else Text(m.text, style = PoemType.Body, color = c.ink2)
                }
                t.warnings.forEach { w ->
                    Text(w, Modifier.padding(top = 8.dp), style = PoemType.Hint, color = c.warn)
                }
                if (t.truncated) Text(stringResource(R.string.computer_file_truncated), Modifier.padding(top = 8.dp), style = PoemType.Hint, color = c.warn)
            }
        }
    }
    if (error != null && transcript != null) Text(error.orEmpty(), Modifier.padding(top = 8.dp), style = PoemType.Hint, color = c.bad)
    if (canResume) Text(stringResource(R.string.computer_subagent_paused), Modifier.padding(top = 8.dp), style = PoemType.Hint, color = c.ink3)
    if (canInterrupt) PoemButton(
        text = stringResource(R.string.computer_subagent_pause),
        onClick = { act("subagent.interrupt", JsonObject(emptyMap())) },
        modifier = Modifier.fillMaxWidth().padding(top = 10.dp),
        kind = ButtonKind.Secondary, size = ButtonSize.Medium, enabled = !busy,
    )
    if (canResume) PoemButton(
        text = stringResource(R.string.computer_subagent_resume),
        onClick = { act("subagent.resume", JsonObject(emptyMap())) },
        modifier = Modifier.fillMaxWidth().padding(top = 10.dp),
        kind = ButtonKind.Secondary, size = ButtonSize.Medium, enabled = !busy,
    )
    if (canStop) PoemButton(
        text = stringResource(R.string.computer_subagent_stop),
        onClick = { act("subagent.stop", JsonObject(emptyMap())) },
        modifier = Modifier.fillMaxWidth().padding(top = 10.dp),
        kind = ButtonKind.Secondary, size = ButtonSize.Medium, enabled = !busy,
    )
    if (canMessage) {
        Row(Modifier.fillMaxWidth().padding(top = 10.dp), verticalAlignment = Alignment.Bottom) {
            Box(
                Modifier.weight(1f)
                    .background(c.fill, RoundedCornerShape(10.dp))
                    .padding(horizontal = 12.dp, vertical = 10.dp),
            ) {
                if (draft.isEmpty()) Text(stringResource(R.string.computer_subagent_message_hint), style = PoemType.Body, color = c.ink3, maxLines = 1)
                BasicTextField(
                    draft, { draft = it; draftRevision++ }, Modifier.fillMaxWidth(),
                    textStyle = PoemType.Body.copy(color = c.ink),
                    cursorBrush = SolidColor(c.accent),
                    maxLines = 4,
                )
            }
            PoemButton(
                text = stringResource(R.string.computer_subagent_send),
                onClick = { send() },
                modifier = Modifier.padding(start = 8.dp),
                kind = ButtonKind.Primary, size = ButtonSize.Medium, enabled = !busy,
            )
        }
    }
    actionError?.let { Text(it, Modifier.padding(top = 8.dp), style = PoemType.Hint, color = c.bad) }
}
