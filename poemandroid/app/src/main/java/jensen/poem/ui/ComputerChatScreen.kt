package jensen.poem.ui

import jensen.poem.ui.theme.PoemTheme

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.animation.core.animateFloat
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.happy.link.AttachmentUploader
import jensen.poem.happy.link.OutgoingAttachment
import jensen.poem.happy.link.Block
import jensen.poem.happy.link.ComputerChat
import jensen.poem.happy.link.ComputerLink
import jensen.poem.happy.link.ComputerToolText
import jensen.poem.happy.link.Message
import jensen.poem.happy.link.Mode
import jensen.poem.happy.link.Question
import jensen.poem.happy.link.SlashCommand
import jensen.poem.happy.link.SlashCommands
import jensen.poem.ui.components.BarIconButton
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.GlassBar
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.PageBackground
import jensen.poem.ui.components.TopBar
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemShapes
import jensen.poem.ui.theme.PoemSize
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.launch
import java.io.ByteArrayOutputStream
import java.util.Base64
import jensen.poem.chat.ui.answerSurface
import jensen.poem.chat.ui.StepText
import jensen.poem.chat.ui.NeedCard
import jensen.poem.chat.ui.MessageArea
import jensen.poem.chat.ui.CardButton
import jensen.poem.chat.ui.BubbleText
import jensen.poem.chat.ui.AnswerText

/** 一张等着随下一条消息发出去的照片:压成 JPEG 后的 base64 和缩略图。 */
private class PickedPhoto(val uri: Uri, val base64: String, val thumb: Bitmap)

/** 一个等着随下一条消息发出去的文件(字节已读进内存,不超过 8 MB)。 */
private class PickedFile(val name: String, val mime: String, val bytes: ByteArray)

/** 电脑会话:界面外观沿用手机一侧的聊天(蓝色用户气泡、淡灰回答底、白色需要你卡片、玻璃输入栏)。 */
@Composable
fun ComputerChatScreen(
    session: ComputerChat,
    /** 发消息用的模型和权限档;没读到电脑的默认值之前为 null,这时不能发。 */
    mode: Mode?,
    onOpenDrawer: () -> Unit,
    /** 从某条消息开新分支 / 回滚到某条消息之前;null 表示这条链路(旧版电脑端)不支持。 */
    onFork: (suspend (messageId: String) -> Unit)? = null,
    onRollback: (suspend (messageId: String) -> Unit)? = null,
    /** 模型切换器里的"管理供应商"(去设置 › 模型 › 电脑对话的供应商);null 不显示切换器。 */
    onManageModels: (() -> Unit)? = null,
    /** 当前电脑对话的 id:权限预设按它所在的工作区读写;null 时权限面板按电脑当前工作区。 */
    chatId: String? = null,
) {
    val state by session.state.collectAsState()
    val link by session.link.collectAsState()
    // App 从后台回来 / 重新进入对话:重新读电脑上还在等待的提问和权限请求(推送在后台时会错过)。
    val lifecycleOwner = androidx.compose.ui.platform.LocalLifecycleOwner.current
    val refreshScope = androidx.compose.runtime.rememberCoroutineScope()
    var showModel by remember { mutableStateOf(false) }
    var showPerm by remember { mutableStateOf(false) }
    var showSubagents by remember { mutableStateOf(false) }
    val computersHub = (androidx.compose.ui.platform.LocalContext.current.applicationContext as? jensen.poem.PoemApp)?.computers
    androidx.compose.runtime.DisposableEffect(lifecycleOwner, session) {
        session.start()
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            if (event == androidx.lifecycle.Lifecycle.Event.ON_START) session.start()
            if (event == androidx.lifecycle.Lifecycle.Event.ON_STOP) session.stop()
            if (event == androidx.lifecycle.Lifecycle.Event.ON_RESUME) {
                refreshScope.launch { runCatching { session.refreshPending() } }
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer); session.stop() }
    }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val c = PoemTheme.colors
    var actionBusy by remember(session) { mutableStateOf(false) }
    fun performMessageAction(action: suspend () -> Unit) {
        if (actionBusy || state.running || state.sending.isNotEmpty() || link != ComputerLink.Online) return
        actionBusy = true
        scope.launch {
            try { action() }
            catch (e: kotlinx.coroutines.CancellationException) { throw e }
            catch (e: Exception) {
                android.widget.Toast.makeText(context, context.getString(R.string.chat_action_failed, e.message ?: e.javaClass.simpleName), android.widget.Toast.LENGTH_LONG).show()
            } finally { actionBusy = false }
        }
    }
    // 点聊天里的本地文件链接:向电脑取文件内容,用代码框显示(只读;范围限于电脑上该会话的工作区)
    var viewer by remember { mutableStateOf<FileView?>(null) }
    if (computersHub != null && chatId != null) {
        androidx.compose.runtime.DisposableEffect(chatId) {
            LinkActions.fileOpener = { path ->
                viewer = FileView(path, loading = true)
                scope.launch {
                    viewer = try {
                        val r = computersHub.callComputer("file.read", kotlinx.serialization.json.buildJsonObject {
                            kotlinx.serialization.json.JsonPrimitive(chatId).let { put("id", it) }
                            put("path", kotlinx.serialization.json.JsonPrimitive(path))
                        })
                        FileView(
                            path = (r["path"] as? kotlinx.serialization.json.JsonPrimitive)?.content ?: path,
                            kind = (r["kind"] as? kotlinx.serialization.json.JsonPrimitive)?.content.orEmpty(),
                            content = (r["content"] as? kotlinx.serialization.json.JsonPrimitive)?.content.orEmpty(),
                            truncated = (r["truncated"] as? kotlinx.serialization.json.JsonPrimitive)?.content == "true",
                        )
                    } catch (e: kotlinx.coroutines.CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        FileView(path, error = e.message ?: e.javaClass.simpleName)
                    }
                }
                true
            }
            onDispose { LinkActions.fileOpener = null }
        }
    }
    viewer?.let { v -> FileViewerSheet(v, onDismiss = { viewer = null }) }
    var input by remember { mutableStateOf("") }
    var commandLoading by remember(session) { mutableStateOf(false) }
    var commandError by remember(session) { mutableStateOf<String?>(null) }
    var commandRefresh by remember(session) { mutableStateOf(0) }
    val choosingCommand = Regex("^/[A-Za-z0-9._:-]*$").matches(input)
    LaunchedEffect(session, choosingCommand, commandRefresh, link) {
        if (choosingCommand && link == ComputerLink.Online) {
            commandLoading = true; commandError = null
            try { session.refreshCommands() }
            catch (e: kotlinx.coroutines.CancellationException) { throw e }
            catch (e: Exception) { commandError = e.message ?: "无法读取电脑命令，请重试" }
            finally { commandLoading = false }
        }
    }
    val photos = remember { mutableStateListOf<PickedPhoto>() }
    val files = remember { mutableStateListOf<PickedFile>() }
    val fileLimit = AttachmentUploader.MAX_BYTES
    val openFile = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) scope.launch {
            val picked = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { readPickedFile(context, uri, fileLimit) }
            when {
                picked == null -> Unit
                picked.bytes.size > fileLimit -> android.widget.Toast.makeText(context, context.getString(R.string.computer_attach_too_large, picked.name), android.widget.Toast.LENGTH_LONG).show()
                else -> files += picked
            }
        }
    }
    var attachMenu by remember { mutableStateOf(false) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) scope.launch { PhotoEncoder.encode(context, uri)?.let { (b64, thumb) -> photos += PickedPhoto(uri, b64, thumb) } }
    }
    val list = rememberLazyListState()
    // 新消息来了(或最后一条在长):停在最底下;人往上翻看历史时不拽回来。
    // "在底下"= 最后一个可见项已经是列表的最后一项(或列表还空着)。
    val atBottom by remember {
        androidx.compose.runtime.derivedStateOf {
            val info = list.layoutInfo
            info.totalItemsCount == 0 || (info.visibleItemsInfo.lastOrNull()?.index ?: 0) >= info.totalItemsCount - 1
        }
    }
    LaunchedEffect(state.messages.size, state.messages.lastOrNull()?.text?.length, state.question?.id) {
        if (atBottom && state.messages.isNotEmpty()) list.scrollToItem(list.layoutInfo.totalItemsCount.coerceAtLeast(1) - 1)
    }
    PageBackground {
        Column(Modifier.fillMaxSize()) {
            TopBar(
                state.title.ifBlank { stringResource(R.string.side_computer) },
                left = PoemIcons.Menu, leftLabel = stringResource(R.string.chat_menu), onLeft = onOpenDrawer,
                subtitle = when {
                    link == ComputerLink.Offline -> stringResource(R.string.computer_presence_offline)
                    link == ComputerLink.Connecting -> stringResource(R.string.computer_presence_checking)
                    link == ComputerLink.Revoked -> stringResource(R.string.computer_revoked)
                    state.question != null -> stringResource(R.string.computer_needs_you)
                    state.running -> stringResource(R.string.computer_working)
                    else -> null
                },
                subtitleColor = if (state.question != null) c.warn else c.accent,
                right = if (computersHub != null && chatId != null && link == ComputerLink.Online) ({
                    BarIconButton(PoemIcons.Apps, stringResource(R.string.computer_subagents_title), { showSubagents = true })
                }) else null,
            )
            if (link != ComputerLink.Online && link != ComputerLink.Revoked && computersHub != null)
                ComputerAvailabilityNote(computersHub, link)
            LazyColumn(Modifier.weight(1f).fillMaxWidth().testTag("computer-messages"), state = list, contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 16.dp, vertical = 8.dp)) {
                if (state.hasMore) item("older") {
                    PoemButton(
                        stringResource(R.string.computer_load_older), { scope.launch { session.loadOlder() } }, Modifier.fillMaxWidth().padding(vertical = 8.dp),
                        kind = ButtonKind.Tonal, size = ButtonSize.Small, enabled = !state.loadingOlder && link == ComputerLink.Online,
                    )
                }
                items(state.messages, key = { it.id }) { message ->
                    val live = state.running && message.id == state.messages.lastOrNull()?.id && message.role != "user"
                    MessageRow(
                        message, sending = message.id in state.sending,
                        onFork = onFork?.let { fork -> { mid -> performMessageAction { fork(mid) } } },
                        onRollback = onRollback?.let { rollback -> { mid -> performMessageAction { rollback(mid); session.refreshHistory() } } },
                        actionsEnabled = link == ComputerLink.Online && !state.running && state.sending.isEmpty() && !actionBusy,
                        live = live && link == ComputerLink.Online,
                        onOpenSubagents = if (computersHub != null && chatId != null && link == ComputerLink.Online) ({ showSubagents = true }) else null,
                    )
                }
                if (link == ComputerLink.Online) state.question?.let { q -> item("question-${q.id}") { QuestionCard(q) { answers -> scope.launch { session.answer(q.id, answers) } } } }
                state.failure?.let { why ->
                    item("failure") {
                        Text(
                            stringResource(R.string.computer_send_failed, why),
                            Modifier.fillMaxWidth().clickable { scope.launch { session.failureShown() } }.padding(vertical = 8.dp),
                            style = PoemType.Caption, color = c.bad,
                        )
                    }
                }
            }
            if (attachMenu) jensen.poem.ui.components.ActionSheet(null, listOf(
                jensen.poem.ui.components.SheetAction(stringResource(R.string.computer_attach_photo)) { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
                jensen.poem.ui.components.SheetAction(stringResource(R.string.computer_attach_file)) { openFile.launch(arrayOf("*/*")) },
            )) { attachMenu = false }
            ComputerComposer(
                input, { input = it }, photos.map { it.thumb }, { photos.removeAt(it) }, files.map { it.name }, { files.removeAt(it) },
                running = state.running, canSend = mode != null && link == ComputerLink.Online && !actionBusy,
                commands = state.slashCommands,
                commandLoading = commandLoading, commandError = commandError,
                onRefreshCommands = { commandRefresh++ },
                onPick = { attachMenu = true },
                onModel = if (onManageModels != null) ({ showModel = true }) else null,
                onPermission = if (computersHub != null && computersHub.hasRelay && link == ComputerLink.Online) ({ showPerm = true }) else null,
                onSend = {
                    val m = mode ?: return@ComputerComposer
                    val text = input
                    val images = photos.map { Block.Image("image/jpeg", it.base64) }
                    input = ""; photos.clear()
                    val outgoing = files.map { OutgoingAttachment(it.name, it.mime, it.bytes) }
                    files.clear()
                    scope.launch { if (outgoing.isEmpty()) session.send(text, m, images) else session.sendWithFiles(text, m, images, outgoing) }
                },
                onStop = { scope.launch { session.abort() } },
            )
        }
    }
    if (showModel && onManageModels != null) ComputerModelSheet(onManage = { showModel = false; onManageModels() }, onDismiss = { showModel = false })
    if (showPerm && computersHub != null) ComputerPermissionSheet(computersHub, chatId, onDismiss = { showPerm = false })
    if (showSubagents && computersHub != null && chatId != null && link == ComputerLink.Online) SubagentSheet(computersHub, chatId, onDismiss = { showSubagents = false })
}

/** 一条消息:用户的是蓝色气泡(带图时图在上),电脑的是淡灰底回答,工具调用是一行小字。 */
@Composable
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
private fun MessageRow(
    message: Message, sending: Boolean, onFork: ((String) -> Unit)? = null, onRollback: ((String) -> Unit)? = null, live: Boolean = false,
    onOpenSubagents: (() -> Unit)? = null,
    actionsEnabled: Boolean = true,
) {
    val c = PoemTheme.colors
    var confirmRollback by remember { mutableStateOf(false) }
    if (message.role == "user") {
        BoxWithConstraints(Modifier.fillMaxWidth().padding(top = 12.dp, bottom = 14.dp), contentAlignment = Alignment.CenterEnd) {
            Column(horizontalAlignment = Alignment.End, modifier = Modifier.widthIn(max = maxWidth * 0.8f)) {
                message.content.filterIsInstance<Block.Image>().forEach { image -> Base64Image(image.data, Modifier.padding(bottom = 6.dp)) }
                val text = message.text
                if (text.isNotBlank()) MessageArea(
                    message.id, jensen.poem.core.agent.QuoteMessage.From.You, text, "selectable-computer-user",
                    Modifier.background(c.accent, PoemShapes.UserBubble),
                    lifted = { Text(text, Modifier.background(c.accent, PoemShapes.UserBubble).padding(14.dp), style = BubbleText, color = c.onAccent) },
                    onBranch = onFork?.takeIf { actionsEnabled }?.let { action -> { action(message.id) } },
                    onRollback = onRollback?.takeIf { actionsEnabled }?.let { { confirmRollback = true } },
                ) {
                    Text(text, Modifier.padding(horizontal = 14.dp, vertical = 10.dp), style = BubbleText, color = c.onAccent)
                }
                MessageActionBar(message.text, enabled = actionsEnabled,
                    onFork = onFork?.let { fork -> { fork(message.id) } },
                    onRollback = onRollback?.let { { confirmRollback = true } })
                if (sending) Text(stringResource(R.string.computer_sending), Modifier.padding(top = 3.dp, end = 4.dp), style = PoemType.Hint, color = c.ink3)
            }
        }
        if (confirmRollback) androidx.compose.material3.AlertDialog(
            onDismissRequest = { confirmRollback = false },
            text = { Text(stringResource(R.string.computer_chat_rollback_confirm)) },
            confirmButton = { androidx.compose.material3.TextButton(enabled = actionsEnabled, onClick = { confirmRollback = false; if (actionsEnabled) onRollback?.invoke(message.id) }) { Text(stringResource(R.string.computer_confirm)) } },
            dismissButton = { androidx.compose.material3.TextButton(onClick = { confirmRollback = false }) { Text(stringResource(R.string.computer_cancel)) } },
        )
        return
    }
    Column(Modifier.fillMaxWidth()) {
        val lastIndex = message.content.lastIndex
        message.content.forEachIndexed { index, block ->
            // 只有这条消息正在生成、且这是它的最后一块时,这一块才是"正在流出来的"
            val tail = live && index == lastIndex
            when (block) {
                is Block.Text -> if (block.text.isNotBlank()) {
                    // 流式:用能容忍没写完的 Markdown 的解析,并平滑揭示新到的文字,末尾带闪烁光标
                    val shown = if (tail) rememberRevealedText(block.text) else block.text
                    MessageArea(
                        "${message.id}:$index", jensen.poem.core.agent.QuoteMessage.From.Poem,
                        MarkdownModel.toPlainText(message.text), "selectable-computer-answer",
                        Modifier.fillMaxWidth().padding(bottom = if (tail) 2.dp else 12.dp).answerSurface(),
                        lifted = { MarkdownText(block.text, AnswerText.copy(color = c.ink), Modifier.padding(14.dp)) },
                        onBranch = onFork?.takeIf { actionsEnabled && (message.role == "assistant" || message.role == "agent") }
                            ?.let { action -> { action(message.id) } },
                    ) {
                        MarkdownText(if (tail) shown + "\u2009" else shown, AnswerText.copy(color = c.ink), streaming = tail)
                    }
                    if (tail) TypingCursor(Modifier.padding(bottom = 12.dp))
                }
                is Block.ToolCall -> androidx.compose.runtime.key(message.id, block.id ?: index) { ToolRow(block, onOpenSubagents = onOpenSubagents) }
                is Block.Image -> Base64Image(block.data, Modifier.padding(bottom = 8.dp))
                is Block.Reasoning -> if (block.text.isNotBlank()) androidx.compose.runtime.key(message.id, index) { ReasoningRow(block.text, live = tail) }
                is Block.Compaction, is Block.Unknown -> Unit
            }
        }
        MessageActionBar(MarkdownModel.toPlainText(message.text), enabled = actionsEnabled,
            onFork = if (message.role == "assistant" || message.role == "agent") onFork?.let { fork -> { fork(message.id) } } else null)
        // 刚开始、还没有任何内容时:显示"思考中"动态点,让人知道电脑在动
        if (live && message.content.none { it is Block.Text && it.text.isNotBlank() || it is Block.Reasoning && it.text.isNotBlank() || it is Block.ToolCall }) {
            ThinkingIndicator()
        }
    }
}

/** 一次工具调用:一行(做了什么),有输出的点开看。在跑是蓝点,失败是红点,做完是灰点。 */
@Composable
private fun ToolRow(call: Block.ToolCall, onOpenSubagents: (() -> Unit)? = null) {
    val c = PoemTheme.colors
    val line = remember(call) { ComputerToolText.line(call) }
    val code = remember(call) { ComputerToolCode.sections(call) }
    val hasDetail = code.isNotEmpty() || line.detail != null
    var open by rememberSaveable(call.id) { mutableStateOf(false) }
    // 子 agent 工具行:点一下只打开子 agent 列表(不展开 detail)
    val isSubagent = call.name.equals("task", true) || call.name.equals("agent", true)
    val rowClick: Modifier = when {
        isSubagent && onOpenSubagents != null -> Modifier.clickable(onClick = onOpenSubagents)
        hasDetail -> Modifier.clickable { open = !open }
        else -> Modifier
    }
    Column(Modifier.fillMaxWidth().padding(bottom = 6.dp)) {
        Row(
            Modifier.fillMaxWidth().then(rowClick).padding(vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp),
        ) {
            Box(Modifier.size(8.dp).background(if (line.failed) c.bad else if (line.running) c.accent else c.ink3, CircleShape))
            Text(line.headline, Modifier.weight(1f), style = StepText, color = if (line.running) c.ink else c.ink2, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (hasDetail && !isSubagent) Icon(PoemIcons.Chevron, null, Modifier.size(14.dp).graphicsLayer { rotationZ = if (open) 90f else 0f }, tint = c.ink3)
        }
        val detail = line.detail
        if (open && hasDetail) {
            Column(Modifier.fillMaxWidth().padding(start = 17.dp, top = 4.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (code.isNotEmpty()) code.forEach { section ->
                    CodeBlockView(section.language, section.text, PoemType.Hint.copy(color = c.ink))
                } else if (detail != null) CodeBlockView("text", detail, PoemType.Hint.copy(color = c.ink))
            }
        }
    }
}

/**
 * 等人回答的问题。权限批准是同一种东西(`isPermission`),所以同一张卡:
 * 每个问题一列可点的选项,单选点了就答;多选先勾再点"确定"。权限只有"允许""拒绝"两个钮并排。
 */
@Composable
private fun QuestionCard(question: Question, onAnswer: (Map<String, List<String>>) -> Unit) {
    val title = if (question.isPermission) stringResource(R.string.computer_permission_title) else stringResource(R.string.computer_question_title)
    val prompt = question.prompts.firstOrNull()
    val body = buildString {
        question.permissionFrom?.let { appendLine(it) }
        question.context?.let { appendLine(it) }
        question.prompts.forEach { appendLine(it.question) }
    }.trim()
    val picked = remember(question.id) { mutableStateListOf<String>() }
    val more = if (question.moreWaiting > 0) stringResource(R.string.computer_more_waiting, question.moreWaiting) else null
    val fullBody = listOfNotNull(body.ifBlank { null }, more).joinToString("\n")
    if (question.isPermission && prompt != null && prompt.options.size == 2) {
        val (allow, deny) = prompt.options.let { it[0] to it[1] }
        NeedCard(title, fullBody) {
            CardButton(stringResource(R.string.computer_deny), onClick = { onAnswer(mapOf(prompt.id to listOf(deny.label))) })
            CardButton(stringResource(R.string.computer_allow), primary = true, onClick = { onAnswer(mapOf(prompt.id to listOf(allow.label))) })
        }
        return
    }
    if (question.isPermission && prompt != null) {
        // 电脑 GUI 的权限请求有几个选项就显示几个(本会话允许、总是允许……);拒绝放最后
        NeedCard(
            title, fullBody,
            options = {
                prompt.options.forEach { o ->
                    val deny = o.label == "deny"
                    PoemButton(
                        permissionDecisionLabel(o.label),
                        { onAnswer(mapOf(prompt.id to listOf(o.label))) },
                        Modifier.fillMaxWidth(), kind = if (o.label == "allow") ButtonKind.Primary else if (deny) ButtonKind.Secondary else ButtonKind.Tonal, size = ButtonSize.Medium,
                    )
                }
            },
        ) {}
        return
    }
    NeedCard(
        title, fullBody,
        options = prompt?.let { p ->
            ({
                p.options.forEach { o ->
                    val on = o.label in picked
                    PoemButton(
                        o.label,
                        {
                            if (!p.multiSelect) onAnswer(mapOf(p.id to listOf(o.label)))
                            else if (on) picked.remove(o.label) else picked.add(o.label)
                        },
                        Modifier.fillMaxWidth(), kind = if (on) ButtonKind.Primary else ButtonKind.Tonal, size = ButtonSize.Medium,
                    )
                }
            })
        },
    ) {
        if (prompt?.multiSelect == true) CardButton(stringResource(R.string.computer_allow), primary = true, onClick = { onAnswer(mapOf(prompt.id to picked.toList())) })
    }
}

/** 输入栏上方的小胶囊按钮:图标 + 文字。 */
@Composable
private fun ComposerChip(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, onClick: () -> Unit, tag: String) {
    val c = PoemTheme.colors
    Row(
        Modifier.clip(CircleShape).background(c.fill, CircleShape).clickable(onClickLabel = label, onClick = onClick).padding(horizontal = 12.dp, vertical = 6.dp).testTag(tag),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(icon, null, Modifier.size(16.dp), tint = c.ink2)
        Text(label, style = PoemType.Caption, color = c.ink2, maxLines = 1)
    }
}

/** 电脑权限弹窗的决策词 → 手机上显示的文字。不认识的原样显示,不吞。 */
@Composable
private fun permissionDecisionLabel(decision: String): String = when (decision) {
    "allow" -> stringResource(R.string.perm_allow_once)
    "allow_session", "allow_poem_session" -> stringResource(R.string.perm_allow_session)
    "allow_global_poem_session" -> stringResource(R.string.perm_allow_global_session)
    "apply_suggestions" -> stringResource(R.string.perm_apply_suggestions)
    "always_allow" -> stringResource(R.string.perm_always_allow)
    "deny" -> stringResource(R.string.computer_deny)
    else -> decision
}

/** 输入栏:玻璃胶囊,左边加照片,右边发送;这一轮在跑时多一个停止。 */
@Composable
private fun ComputerComposer(
    text: String, onText: (String) -> Unit,
    thumbs: List<Bitmap>, onRemovePhoto: (Int) -> Unit,
    fileNames: List<String>, onRemoveFile: (Int) -> Unit,
    running: Boolean, canSend: Boolean,
    onPick: () -> Unit, onSend: () -> Unit, onStop: () -> Unit,
    /** 选供应商和 API / 设权限:为 null 的不显示。 */
    onModel: (() -> Unit)? = null, onPermission: (() -> Unit)? = null,
    commands: List<SlashCommand> = emptyList(),
    commandLoading: Boolean = false, commandError: String? = null,
    onRefreshCommands: () -> Unit = {},
) {
    val c = PoemTheme.colors
    val ready = canSend && (text.isNotBlank() || thumbs.isNotEmpty() || fileNames.isNotEmpty())
    Column(
        Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
            .padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 6.dp),
    ) {
        if (Regex("^/[A-Za-z0-9._:-]*$").matches(text)) {
            Column(Modifier.fillMaxWidth().background(c.fill, PoemShapes.Button).padding(10.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text(if (commandLoading) "正在读取电脑命令…" else "电脑命令", style = PoemType.Caption, color = c.ink2)
                    Text("刷新", Modifier.clickable(enabled = canSend, onClick = onRefreshCommands), style = PoemType.Caption, color = c.accent)
                }
                val matches = SlashCommands.matching(commands, text.drop(1))
                if (commandError != null) Text(commandError, style = PoemType.Caption, color = c.ink2)
                if (!commandLoading && matches.isEmpty()) Text("暂无匹配命令，可刷新或直接输入完整命令", style = PoemType.Caption, color = c.ink3)
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 200.dp)) {
                    items(matches, key = { it.name }) { command ->
                        Column(Modifier.fillMaxWidth().clickable { onText("/${command.name}" + if (command.hasArguments) " " else "") }.padding(vertical = 8.dp)) {
                            Text("/${command.name}" + command.aliases.takeIf { it.isNotEmpty() }?.joinToString(" /", prefix = "  /").orEmpty(), style = PoemType.Body, color = c.ink)
                            Text(command.description, style = PoemType.Caption, color = c.ink2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
            }
        }
        if (thumbs.isNotEmpty()) Row(Modifier.padding(bottom = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            thumbs.forEachIndexed { i, bmp ->
                Box {
                    Image(bmp.asImageBitmap(), null, Modifier.size(56.dp).clip(PoemShapes.Button), contentScale = ContentScale.Crop)
                    Box(
                        Modifier.align(Alignment.TopEnd).size(20.dp).background(c.ink, CircleShape).clip(CircleShape)
                            .clickable(onClickLabel = stringResource(R.string.computer_attach_remove)) { onRemovePhoto(i) },
                        contentAlignment = Alignment.Center,
                    ) { Icon(PoemIcons.Close, null, Modifier.size(12.dp), tint = c.bg) }
                }
            }
        }
        fileNames.forEachIndexed { i, name ->
            Row(Modifier.padding(bottom = 6.dp).background(c.fill, PoemShapes.Button).padding(start = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(name, Modifier.weight(1f, fill = false), style = PoemType.Caption, color = c.ink2, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Box(Modifier.size(32.dp).clickable(onClickLabel = stringResource(R.string.computer_attach_remove)) { onRemoveFile(i) }, contentAlignment = Alignment.Center) { Icon(PoemIcons.Close, null, Modifier.size(14.dp), tint = c.ink2) }
            }
        }
        Row(Modifier.padding(bottom = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ComposerChip(PoemIcons.ListChecks, "/ 命令", { onText("/") }, "computer-commands-btn")
            onModel?.let { ComposerChip(PoemIcons.Spark, stringResource(R.string.model_btn), it, "computer-model-btn") }
            onPermission?.let { ComposerChip(PoemIcons.Shield, stringResource(R.string.perm_btn), it, "computer-permission-btn") }
        }
        GlassBar(Modifier.fillMaxWidth()) {
            Box(
                Modifier.size(PoemSize.IconButton).clip(CircleShape).clickable(onClickLabel = stringResource(R.string.computer_attach_photo), onClick = onPick),
                contentAlignment = Alignment.Center,
            ) { Icon(PoemIcons.Plus, stringResource(R.string.computer_attach_photo), Modifier.size(PoemSize.Icon), tint = c.ink) }
            Box(Modifier.weight(1f).padding(start = 2.dp, end = 4.dp, top = 6.dp, bottom = 6.dp)) {
                if (text.isEmpty()) Text(stringResource(R.string.computer_input_hint), style = PoemType.Body, color = c.ink3, maxLines = 1)
                BasicTextField(
                    text, onText, Modifier.fillMaxWidth().testTag("computer-field"),
                    textStyle = PoemType.Body.copy(color = c.ink), cursorBrush = SolidColor(c.accent), maxLines = 5,
                )
            }
            if (running) Box(
                Modifier.size(PoemSize.IconButton).background(c.ink, CircleShape).clip(CircleShape)
                    .clickable(enabled = canSend, onClickLabel = stringResource(R.string.computer_stop), onClick = onStop).testTag("computer-stop"),
                contentAlignment = Alignment.Center,
            ) { Icon(PoemIcons.Stop, stringResource(R.string.computer_stop), Modifier.size(26.dp), tint = c.bg) }
            if (!running || ready) Box(
                Modifier.size(PoemSize.IconButton).background(if (ready) c.accent else c.greySoft, CircleShape).clip(CircleShape)
                    .clickable(enabled = ready, onClickLabel = stringResource(R.string.chat_send), onClick = onSend).testTag("computer-send"),
                contentAlignment = Alignment.Center,
            ) { Icon(PoemIcons.Up, stringResource(R.string.chat_send), Modifier.size(20.dp), tint = if (ready) c.onAccent else c.ink3) }
        }
    }
}

/** base64 的图(电脑发来的,或自己刚发的)。解不开就不画,不崩。 */
@Composable
private fun Base64Image(data: String, modifier: Modifier = Modifier) {
    val bitmap = remember(data) { runCatching { Base64.getMimeDecoder().decode(data).let { BitmapFactory.decodeByteArray(it, 0, it.size) } }.getOrNull() }
    if (bitmap != null) Image(bitmap.asImageBitmap(), null, modifier.widthIn(max = 260.dp).clip(PoemShapes.Button), contentScale = ContentScale.Fit)
}

/** 选好的照片压成适合发送的 JPEG:长边不超过 [MAX_EDGE]、质量 [QUALITY],缩略图给输入栏上方用。 */
internal object PhotoEncoder {
    private const val MAX_EDGE = 2048
    private const val QUALITY = 85
    private const val THUMB = 160

    suspend fun encode(context: android.content.Context, uri: Uri): Pair<String, Bitmap>? = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
        runCatching {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            context.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
            val sample = sampleSize(bounds.outWidth, bounds.outHeight, MAX_EDGE)
            val bmp = context.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, BitmapFactory.Options().apply { inSampleSize = sample }) } ?: return@runCatching null
            val out = ByteArrayOutputStream()
            bmp.compress(Bitmap.CompressFormat.JPEG, QUALITY, out)
            val thumb = Bitmap.createScaledBitmap(bmp, THUMB, (THUMB * bmp.height.toFloat() / bmp.width).toInt().coerceAtLeast(1), true)
            Base64.getEncoder().encodeToString(out.toByteArray()) to thumb
        }.getOrNull()
    }

    /** 缩到长边不超过 [limit] 的最小 2 的幂倍数(BitmapFactory 的 inSampleSize 只认 2 的幂)。 */
    internal fun sampleSize(width: Int, height: Int, limit: Int): Int {
        var sample = 1
        var longest = maxOf(width, height)
        while (longest / 2 >= limit) { longest /= 2; sample *= 2 }
        return sample
    }
}

/** 选了"电脑"但还没打开任何会话时的正文:一句话说明,左上角仍有菜单打开侧栏去选会话。 */
@Composable
fun ComputerHomeHint(onOpenDrawer: () -> Unit) {
    PageBackground {
        Column(Modifier.fillMaxSize()) {
            TopBar(
                stringResource(R.string.side_computer),
                left = PoemIcons.Menu, leftLabel = stringResource(R.string.chat_menu), onLeft = onOpenDrawer,
            )
            Text(
                stringResource(R.string.computer_empty), Modifier.fillMaxWidth().padding(24.dp).testTag("computer-home-hint"),
                style = PoemType.Body, color = PoemTheme.colors.ink3,
            )
        }
    }
}

/** 思考过程:一行"思考",点开看全文(链接可点、长按有菜单)。 */
@Composable
internal fun ReasoningRow(text: String, live: Boolean = false) {
    val c = PoemTheme.colors
    var expanded by rememberSaveable { mutableStateOf(live) }
    var manuallyToggled by rememberSaveable { mutableStateOf(false) }
    val styles = remember(c) { jensen.poem.ui.MarkdownModel.Styles.of(c) }
    // Follow streaming state until the user chooses; incoming text must not reopen a collapsed row.
    LaunchedEffect(live) { if (!manuallyToggled) expanded = live }
    Column(Modifier.fillMaxWidth().padding(bottom = 6.dp)) {
        Row(Modifier.fillMaxWidth().clickable { manuallyToggled = true; expanded = !expanded }.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(PoemIcons.Chevron, null, Modifier.size(14.dp).graphicsLayer { rotationZ = if (expanded) 90f else 0f }, tint = c.ink3)
            if (live) PulsingDot()
            Text(
                stringResource(if (live) R.string.computer_thinking else R.string.cap_reasoning),
                style = StepText, color = if (live) c.accent else c.ink3,
            )
            if (live) DotsEllipsis()
        }
        if (expanded) LinkedText(
            remember(text, styles) { Linkify.annotate(text, styles.link) },
            PoemType.Hint, Modifier.fillMaxWidth().padding(top = 2.dp).background(c.fill, PoemShapes.Button).padding(10.dp), color = c.ink2,
        )
    }
}

/**
 * 读选好的文件:名字和类型来自系统,字节最多读 limit+1 个(超限由调用方提示,不把大文件整个读进内存)。
 */
private fun readPickedFile(context: android.content.Context, uri: Uri, limit: Int): PickedFile? = runCatching {
    val resolver = context.contentResolver
    val name = resolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
        ?: uri.lastPathSegment?.substringAfterLast('/') ?: "file"
    val bytes = resolver.openInputStream(uri)?.use { input ->
        val out = ByteArrayOutputStream()
        val buf = ByteArray(64 * 1024)
        while (out.size() <= limit) {
            val n = input.read(buf)
            if (n < 0) break
            out.write(buf, 0, n)
        }
        out.toByteArray()
    } ?: return@runCatching null
    PickedFile(name, resolver.getType(uri) ?: "application/octet-stream", bytes)
}.getOrNull()

// ── 流式显示的动态效果 ───────────────────────────────────────────────────────

/**
 * 平滑揭示新到的文字:电脑端的文字是一块一块到的,直接显示会"一跳一跳"。
 * 这里让显示的长度每帧向目标追一小截(落后越多追得越快),看起来是连续流出的。
 * 动画关闭("减少动态效果")时直接显示全部。
 */
@Composable
private fun rememberRevealedText(full: String): String {
    if (PoemTheme.reduceMotion) return full
    var shown by remember { mutableStateOf(full.length) }
    // 文字变短(换了一条/被改写)就重置,不能停在越界的位置
    if (shown > full.length) shown = full.length
    LaunchedEffect(full) {
        while (shown < full.length) {
            val behind = full.length - shown
            // 落后 1-20 个字符:每帧 1 个;落后越多步子越大,最多一帧追 1/6,保证不会越追越远
            shown = (shown + maxOf(1, behind / 6)).coerceAtMost(full.length)
            // 不要停在一个代理对(emoji 等)的中间
            if (shown in 1 until full.length && Character.isHighSurrogate(full[shown - 1])) shown++
            kotlinx.coroutines.delay(16)
        }
    }
    return full.substring(0, shown.coerceAtMost(full.length))
}

/** 文字末尾闪烁的光标。 */
@Composable
private fun TypingCursor(modifier: Modifier = Modifier) {
    val c = PoemTheme.colors
    if (PoemTheme.reduceMotion) { Box(modifier.size(width = 8.dp, height = 14.dp).background(c.accent, CircleShape)); return }
    val alpha by androidx.compose.animation.core.rememberInfiniteTransition(label = "cursor").animateFloat(
        0.15f, 1f,
        androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(520), androidx.compose.animation.core.RepeatMode.Reverse),
        label = "cursorAlpha",
    )
    Box(modifier.size(width = 8.dp, height = 14.dp).graphicsLayer { this.alpha = alpha }.background(c.accent, CircleShape))
}

/** 呼吸的小圆点:表示"正在思考"。 */
@Composable
private fun PulsingDot() {
    val c = PoemTheme.colors
    val t = androidx.compose.animation.core.rememberInfiniteTransition(label = "think")
    val scale by t.animateFloat(
        0.6f, 1f,
        androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(700), androidx.compose.animation.core.RepeatMode.Reverse),
        label = "thinkScale",
    )
    val still = PoemTheme.reduceMotion
    Box(Modifier.size(8.dp).graphicsLayer { scaleX = if (still) 1f else scale; scaleY = if (still) 1f else scale }.background(c.accent, CircleShape))
}

/** "..." 依次亮起的三个点。 */
@Composable
private fun DotsEllipsis() {
    val c = PoemTheme.colors
    if (PoemTheme.reduceMotion) { Text("…", style = StepText, color = c.accent); return }
    val t = androidx.compose.animation.core.rememberInfiniteTransition(label = "dots")
    val phase by t.animateFloat(
        0f, 3f,
        androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(1200, easing = androidx.compose.animation.core.LinearEasing)),
        label = "dotsPhase",
    )
    Row(horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically) {
        for (i in 0 until 3) {
            val on = ((phase.toInt() - i).mod(3)) == 0
            Box(Modifier.size(4.dp).graphicsLayer { alpha = if (on) 1f else 0.3f }.background(c.accent, CircleShape))
        }
    }
}

/** 还没有任何输出时的"思考中"提示。 */
@Composable
private fun ThinkingIndicator() {
    val c = PoemTheme.colors
    Row(Modifier.padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        PulsingDot()
        Text(stringResource(R.string.computer_thinking), style = StepText, color = c.accent)
        DotsEllipsis()
    }
}

/** 正在查看的电脑文件。 */
private data class FileView(
    val path: String, val kind: String = "", val content: String = "", val truncated: Boolean = false,
    val loading: Boolean = false, val error: String? = null,
)

/** 文件内容弹窗:顶部文件名,下面是代码框(复制、长文件折叠沿用 CodeBlockView);markdown 文件按 Markdown 渲染。 */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
private fun FileViewerSheet(v: FileView, onDismiss: () -> Unit) {
    val c = PoemTheme.colors
    androidx.compose.material3.ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = androidx.compose.material3.rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = c.surface,
    ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(bottom = 24.dp)) {
            Text(
                v.path.substringAfterLast('\\').substringAfterLast('/'), style = PoemType.Title, color = c.ink,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            Text(v.path, Modifier.padding(top = 2.dp, bottom = 10.dp), style = PoemType.Hint, color = c.ink3, maxLines = 2, overflow = TextOverflow.Ellipsis)
            when {
                v.loading -> Text(stringResource(R.string.computer_file_loading), style = PoemType.Body, color = c.ink3)
                v.error != null -> Text(v.error, style = PoemType.Body, color = c.bad)
                v.kind == "markdown" -> Box(Modifier.fillMaxWidth().heightIn(max = 560.dp).verticalScroll(androidx.compose.foundation.rememberScrollState())) {
                    MarkdownText(v.content, AnswerText.copy(color = c.ink), Modifier.fillMaxWidth())
                }
                else -> Box(Modifier.fillMaxWidth().heightIn(max = 560.dp).verticalScroll(androidx.compose.foundation.rememberScrollState())) {
                    // 语言标签取扩展名,CodeBlockView 顶上显示
                    CodeBlockView(v.path.substringAfterLast('.', "").lowercase(), v.content, AnswerText.copy(color = c.ink))
                }
            }
            if (v.truncated) Text(stringResource(R.string.computer_file_truncated), Modifier.padding(top = 8.dp), style = PoemType.Hint, color = c.warn)
        }
    }
}
