package jensen.poem.wechat.ui

import jensen.poem.ui.theme.PoemTheme

import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.CapabilityTag
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.PoemCard
import jensen.poem.ui.components.PoemDialog
import jensen.poem.ui.components.PoemSwitch
import jensen.poem.ui.components.PageScaffold
import jensen.poem.ui.components.PillTone
import jensen.poem.ui.components.RowValue
import jensen.poem.ui.components.StateCard
import jensen.poem.ui.components.StatusPill
import jensen.poem.ui.components.TileTone
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemAppTheme
import jensen.poem.ui.theme.PoemType
import jensen.poem.wechat.WechatConnectionState
import jensen.poem.wechat.WechatRuntime
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import jensen.poem.ui.QrCodeImage
import jensen.poem.ui.encodeQr
import jensen.poem.ui.WechatBindingScreen

/** 设置首页的状态胶囊；未绑定不影响页面的「一切就绪」检查。 */
@Composable
internal fun WechatEntryStatus(state: WechatConnectionState, bound: Boolean) {
    val (text, tone) = when (state) {
        WechatConnectionState.Connected -> R.string.wechat_status_connected to PillTone.Ok
        WechatConnectionState.Connecting -> R.string.wechat_status_connecting to PillTone.Accent
        WechatConnectionState.Off -> R.string.wechat_status_paused to PillTone.Neutral
        is WechatConnectionState.Failed -> R.string.wechat_status_failed to PillTone.Warn
        WechatConnectionState.NeedsBinding -> if (bound) {
            R.string.wechat_status_rebind to PillTone.Warn
        } else R.string.wechat_status_disconnected to PillTone.Neutral
    }
    StatusPill(stringResource(text), tone)
}

/** 设置 › 微信：绑定只负责扫码，消息监听和任务执行仍由同一个运行时负责。 */
@Composable
fun WechatSettingsScreen(runtime: WechatRuntime, onBack: () -> Unit, currentComputerChatId: String? = null) {
    val state by runtime.state.collectAsState()
    val allowUnlock by runtime.allowUnlock.collectAsState()
    val scope = rememberCoroutineScope()
    val binding by runtime.binding.collectAsState()
    val computerExchange by runtime.store.computerExchangeState.collectAsState()
    var selecting by remember { mutableStateOf(false) }
    val scrollState = rememberScrollState()
    var changeDestination by remember { mutableStateOf(false) }
    var bound by remember { mutableStateOf(runtime.store.account() != null) }
    var loginContent by remember { mutableStateOf<String?>(null) }
    var loginBusy by remember { mutableStateOf(false) }
    var loginError by remember { mutableStateOf<String?>(null) }
    var loginGeneration by remember { mutableIntStateOf(0) }
    var loginJob by remember { mutableStateOf<Job?>(null) }
    var actionBusy by remember { mutableStateOf(false) }
    var actionError by remember { mutableStateOf<String?>(null) }
    var confirmUnbind by remember { mutableStateOf(false) }
    var confirmRetryReply by remember { mutableStateOf(false) }
    var confirmFinishWait by remember { mutableStateOf(false) }
    val loginFailedText = stringResource(R.string.wechat_login_failed)
    val expiredText = stringResource(R.string.wechat_qr_expired)
    val actionFailedText = stringResource(R.string.wechat_action_failed)

    fun changeUnlockAllowed(allowed: Boolean) {
        if (actionBusy || loginBusy) return
        actionBusy = true
        actionError = null
        scope.launch {
            try {
                withContext(Dispatchers.IO) { runtime.setUnlockAllowed(allowed) }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                actionError = actionFailedText
            } finally {
                actionBusy = false
            }
        }
    }

    // 服务端确认和本地取消可能同时发生；最终以已经持久化的账号为准。
    LaunchedEffect(state) { bound = runtime.store.account() != null }

    fun cancelLogin() {
        loginGeneration++
        loginJob?.cancel()
        loginJob = null
        loginContent = null
        loginBusy = false
        loginError = null
    }

    fun startLogin(target: jensen.poem.wechat.WechatBinding) {
        if (loginJob != null) return
        actionError = null
        loginError = null
        loginContent = null
        loginBusy = true
        val generation = ++loginGeneration
        loginJob = scope.launch {
            try {
                val start = runtime.startLogin()
                val key = start.qrcode?.takeIf { it.isNotBlank() }
                val content = start.qrContent?.takeIf { it.isNotBlank() }
                if (key == null || content == null) error("Incomplete QR login response")
                encodeQr(content)
                if (loginGeneration == generation) {
                    loginContent = content
                    loginBusy = false
                }
                val account = runtime.awaitLogin(key, target)
                if (loginGeneration == generation) {
                    loginContent = null
                    if (account == null) loginError = expiredText else bound = true
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (loginGeneration == generation) {
                    loginContent = null
                    loginError = e.message ?: loginFailedText
                }
            } finally {
                if (loginGeneration == generation) {
                    loginBusy = false
                    loginJob = null
                }
            }
        }
    }

    DisposableEffect(Unit) { onDispose { loginJob?.cancel() } }

    if (selecting) {
        WechatBindingScreen(runtime, currentComputerChatId, onBack = { selecting = false }) { target ->
            selecting = false
            if (!changeDestination) startLogin(target) else {
                actionBusy = true
                actionError = null
                scope.launch {
                    try { withContext(Dispatchers.IO) { runtime.bindConversation(target) } }
                    catch (e: CancellationException) { throw e }
                    catch (e: Exception) { actionError = e.message ?: actionFailedText }
                    finally { actionBusy = false }
                }
            }
        }
        return
    }

    PageScaffold(stringResource(R.string.wechat_title), { cancelLogin(); onBack() }, scrollState = scrollState) {
        val status = when {
            loginContent != null -> Triple(
                stringResource(R.string.wechat_status_waiting),
                stringResource(R.string.wechat_state_waiting_detail), TileTone.Accent,
            )
            loginBusy -> Triple(
                stringResource(R.string.wechat_status_preparing),
                stringResource(R.string.wechat_state_preparing_detail), TileTone.Accent,
            )
            else -> wechatStateCopy(state, bound, binding?.mode == jensen.poem.wechat.WechatMode.Computer)
        }
        StateCard(PoemIcons.Chats, status.first, status.second, status.third, Modifier.testTag("wechat-status"))
        (state as? WechatConnectionState.Failed)?.let { failure ->
            FooterNote(failure.message, color = PoemTheme.colors.bad)
            if (computerExchange?.replyText != null) {
                PoemButton("重试电脑结果回传", { confirmRetryReply = true }, Modifier.fillMaxWidth(), enabled = !actionBusy)
            }
        }
        if (binding?.mode == jensen.poem.wechat.WechatMode.Computer && computerExchange != null) {
            FooterNote(if (computerExchange?.replyText != null) "电脑结果已保存，等待微信确认送达。"
                else "本轮消息已持久保存，正在等待电脑回复；返回其他页面不会取消此会话。")
            if (computerExchange?.sent == true && computerExchange?.replyText == null) {
                TextButton(enabled = !actionBusy, onClick = { confirmFinishWait = true }) { Text("电脑任务已结束？检查并结束等待") }
            }
        }

        GroupLabel("绑定会话")
        GroupCard {
            ListRow(PoemIcons.Chats, binding?.title ?: "尚未选择会话",
                binding?.let { (if (it.mode == jensen.poem.wechat.WechatMode.Phone) "手机模式" else "电脑模式") + " · " + it.conversationId.take(12) }
                    ?: "绑定前可选择当前会话、已有会话或新建会话", first = true,
                onClick = if (actionBusy || loginJob != null) null else ({ changeDestination = bound; selecting = true })) {
                RowValue("选择")
            }
        }

        GroupLabel(stringResource(R.string.wechat_how))
        GroupCard {
            Text(
                "微信消息会进入你选择的手机或电脑会话，沿用其聊天记录。电脑模式需要登录 Poem 并保持电脑在线；付款和敏感权限仍需在 Poem 中确认。", Modifier.padding(16.dp),
                style = PoemType.Body, color = PoemTheme.colors.ink2,
            )
        }

        if (!bound && loginContent == null) {
            PoemButton(
                stringResource(if (loginError == null) R.string.wechat_bind else R.string.wechat_bind_retry),
                { changeDestination = false; selecting = true }, Modifier.fillMaxWidth(), enabled = !loginBusy,
            )
        }
        loginError?.let { FooterNote(it, color = PoemTheme.colors.bad) }

        loginContent?.let { content ->
            PoemCard(Modifier.padding(bottom = 12.dp).testTag("wechat-login")) {
                Column(Modifier.fillMaxWidth().padding(20.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(stringResource(R.string.wechat_qr_title), style = PoemType.BodyStrong, color = PoemTheme.colors.ink)
                    QrCodeImage(
                        content, stringResource(R.string.wechat_qr_title),
                        Modifier.padding(vertical = 16.dp).size(240.dp).testTag("wechat-qr"),
                    )
                    Text(
                        stringResource(R.string.wechat_qr_help), style = PoemType.Caption,
                        color = PoemTheme.colors.ink2, textAlign = TextAlign.Center,
                    )
                    PoemButton(
                        stringResource(R.string.cancel), ::cancelLogin, Modifier.fillMaxWidth().padding(top = 8.dp),
                        kind = ButtonKind.Text,
                    )
                }
            }
        }

        if (bound && loginContent == null) {
            GroupLabel(stringResource(R.string.wechat_connection))
            GroupCard {
                val receiving = state !is WechatConnectionState.Off && state !is WechatConnectionState.NeedsBinding
                ListRow(
                    PoemIcons.Message, stringResource(R.string.wechat_receive),
                    stringResource(R.string.wechat_receive_sub), first = true,
                    onClick = if (actionBusy) null else ({
                        val target = !receiving
                        actionBusy = true
                        actionError = null
                        scope.launch {
                            try {
                                withContext(Dispatchers.IO) { runtime.setEnabled(target) }
                            } catch (e: CancellationException) {
                                throw e
                            } catch (_: Exception) {
                                actionError = actionFailedText
                            } finally {
                                actionBusy = false
                            }
                        }
                    }),
                ) {
                    PoemSwitch(receiving, null, Modifier.testTag("wechat-enabled"), enabled = !actionBusy)
                }
                ListRow(
                    PoemIcons.Key, stringResource(R.string.wechat_allow_unlock),
                    stringResource(R.string.wechat_allow_unlock_sub),
                ) {
                    PoemSwitch(
                        allowUnlock, ::changeUnlockAllowed, Modifier.testTag("wechat-allow-unlock"),
                        enabled = !actionBusy && !loginBusy && binding?.mode == jensen.poem.wechat.WechatMode.Phone,
                    )
                }
                ListRow(PoemIcons.Chats, stringResource(R.string.wechat_bound_account)) {
                    RowValue(stringResource(R.string.wechat_current_account))
                }
                ListRow(PoemIcons.Shield, stringResource(R.string.wechat_message_scope)) {
                    RowValue(stringResource(R.string.wechat_owner_private))
                }
            }
            FooterNote(stringResource(
                R.string.wechat_allow_unlock_foot,
                stringResource(R.string.mcp_title),
                stringResource(R.string.mcp_advanced),
                stringResource(R.string.device_access_title),
            ))
            PoemButton(
                stringResource(R.string.wechat_rebind), { changeDestination = false; selecting = true }, Modifier.fillMaxWidth(),
                kind = ButtonKind.Secondary, enabled = !loginBusy && !actionBusy,
            )
            TextButton({ confirmUnbind = true }, Modifier.fillMaxWidth(), enabled = !actionBusy && !loginBusy) {
                Text(stringResource(R.string.wechat_unbind), color = PoemTheme.colors.bad)
            }
        }
        actionError?.let { FooterNote(it, color = PoemTheme.colors.bad) }

        GroupLabel(stringResource(R.string.wechat_capabilities))
        GroupCard {
            ListRow(null, stringResource(R.string.wechat_capability_text), first = true) {
                CapabilityTag(stringResource(R.string.wechat_supported))
            }
            ListRow(null, stringResource(R.string.wechat_capability_replies)) {
                CapabilityTag(stringResource(R.string.wechat_supported))
            }
            ListRow(null, stringResource(R.string.wechat_capability_phone), stringResource(R.string.wechat_capability_phone_sub)) {
                CapabilityTag(stringResource(R.string.wechat_phone_only))
            }
            ListRow(null, stringResource(R.string.wechat_capability_later)) {
                CapabilityTag(stringResource(R.string.wechat_later))
            }
        }
        FooterNote("微信凭据加密保存在本机。手机模式使用本机模型配置；电脑模式使用 Poem 账号和电脑会话配置。聊天历史保存在原会话中，解除微信绑定不会删除原会话。")
    }

    if (confirmUnbind) {
        PoemDialog(
            onDismissRequest = { confirmUnbind = false },
            title = { Text(stringResource(R.string.wechat_unbind_title)) },
            text = { Text(stringResource(R.string.wechat_unbind_body)) },
            confirmButton = {
                TextButton({
                    confirmUnbind = false
                    actionBusy = true
                    actionError = null
                    scope.launch {
                        try {
                            withContext(Dispatchers.IO) { runtime.unbind() }
                            bound = false
                        } catch (e: CancellationException) {
                            throw e
                        } catch (_: Exception) {
                            actionError = actionFailedText
                        } finally {
                            actionBusy = false
                        }
                    }
                }) { Text(stringResource(R.string.wechat_unbind), color = PoemTheme.colors.bad) }
            },
            dismissButton = { TextButton({ confirmUnbind = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
    if (confirmRetryReply) PoemDialog(
        onDismissRequest = { confirmRetryReply = false },
        title = { Text("重新发送已保存的结果？") },
        text = { Text("只重发电脑结果，不会重新执行任务。如果上次微信回传实际已成功但确认丢失，微信可能收到重复结果。") },
        confirmButton = { TextButton(onClick = {
            confirmRetryReply = false
            actionBusy = true
            scope.launch {
                try { withContext(Dispatchers.IO) { runtime.retryComputerReply() } }
                catch (e: CancellationException) { throw e }
                catch (e: Exception) { actionError = e.message ?: actionFailedText }
                finally { actionBusy = false }
            }
        }) { Text("仅重发结果") } },
        dismissButton = { TextButton(onClick = { confirmRetryReply = false }) { Text("取消") } },
    )
    if (confirmFinishWait) PoemDialog(
        onDismissRequest = { confirmFinishWait = false },
        title = { Text("检查并结束本轮等待？") },
        text = { Text("先检查电脑状态，只有任务已结束且没有待回答问题时才会结束微信侧等待。原会话、聊天历史和未发送的新消息都会保留；不会重新执行本轮任务。") },
        confirmButton = { TextButton(onClick = {
            confirmFinishWait = false
            actionBusy = true
            actionError = null
            scope.launch {
                try { withContext(Dispatchers.IO) { runtime.finishComputerWait() } }
                catch (e: CancellationException) { throw e }
                catch (e: Exception) { actionError = e.message ?: actionFailedText }
                finally { actionBusy = false }
            }
        }) { Text("检查并结束等待") } },
        dismissButton = { TextButton(onClick = { confirmFinishWait = false }) { Text("取消") } },
    )
}

@Composable
private fun wechatStateCopy(state: WechatConnectionState, bound: Boolean, computer: Boolean): Triple<String, String, TileTone> = when (state) {
    WechatConnectionState.Connected -> Triple(
        stringResource(R.string.wechat_status_connected), if (computer) "微信与电脑已连接，消息将在所绑定的电脑会话中继续。" else stringResource(R.string.wechat_state_connected_detail), TileTone.Ok)
    WechatConnectionState.Connecting -> Triple(
        stringResource(R.string.wechat_status_connecting), if (computer) "正在连接微信与所绑定的电脑会话，待处理消息会保留。" else stringResource(R.string.wechat_state_connecting_detail), TileTone.Accent)
    WechatConnectionState.Off -> Triple(
        stringResource(R.string.wechat_status_paused), stringResource(R.string.wechat_state_paused_detail), TileTone.Neutral)
    is WechatConnectionState.Failed -> Triple(
        stringResource(R.string.wechat_status_failed), stringResource(R.string.wechat_state_failed_detail), TileTone.Bad)
    WechatConnectionState.NeedsBinding -> if (bound) Triple(
        stringResource(R.string.wechat_status_rebind), stringResource(R.string.wechat_state_rebind_detail), TileTone.Warn)
    else Triple(
        stringResource(R.string.wechat_status_disconnected), stringResource(R.string.wechat_state_disconnected_detail), TileTone.Neutral)
}
