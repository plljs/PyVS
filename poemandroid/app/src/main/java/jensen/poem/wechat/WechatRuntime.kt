package jensen.poem.wechat

import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.util.Log
import jensen.poem.BuildConfig
import jensen.poem.PoemApp
import jensen.poem.R
import jensen.poem.i18n.tr
import jensen.poem.core.action.ConfirmChoice
import jensen.poem.core.net.NetProxy
import jensen.poem.core.run.ChannelGateway
import jensen.poem.core.run.ChannelPeer
import jensen.poem.core.run.Delivery
import jensen.poem.core.run.MemoryOwnerIdentity
import jensen.poem.core.run.RunId
import jensen.poem.core.cap.wechat.WechatAccount
import jensen.poem.core.cap.wechat.WechatApi
import jensen.poem.core.cap.wechat.WechatHttpException
import jensen.poem.core.cap.wechat.WechatQrStart
import jensen.poem.settings.FeatureFlags
import jensen.poem.task.TaskService
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit
import kotlin.math.min

sealed interface WechatConnectionState {
    data object Off : WechatConnectionState
    data object NeedsBinding : WechatConnectionState
    data object Connecting : WechatConnectionState
    data object Connected : WechatConnectionState
    data class Failed(val message: String) : WechatConnectionState
}

/** 单账号微信运行时：明确绑定到手机或电脑会话，重连不重新分配会话。 */
class WechatRuntime(
    private val context: Context,
    val store: WechatStore,
    client: OkHttpClient? = null,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val http = client ?: NetProxy.shared.client(OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS).writeTimeout(20, TimeUnit.SECONDS)
        .readTimeout(45, TimeUnit.SECONDS))
    private val api = WechatApi(http, BuildConfig.VERSION_NAME)
    private val owners = MemoryOwnerIdentity()
    private val app get() = context.applicationContext as PoemApp
    val conversations get() = app.conversations
    val computers get() = app.computers
    val binding get() = store.binding
    private val bindingLock = Mutex()
    @Volatile private var changingBinding = false
    @Volatile private var computerReady = false
    @Volatile private var wechatReady = false
    @Volatile private var computerFailure: String? = null
    @Volatile private var pollFailure: String? = null
    private val computerBridge: WechatComputerBridge = WechatComputerBridge(context, store, { channel },
        failed = { message -> computerReady = false; computerFailure = message; publishConnectionState() },
        connected = { computerReady = true; computerFailure = null; publishConnectionState() })
    private fun activeAsk(thread: String): Delivery.Ask? = if (store.destination()?.mode == WechatMode.Computer)
        computerBridge.activeAsk(thread) else app.taskState.run(thread)?.activeAsk
    private val gateway = ChannelGateway(owners,
        ::activeAsk,
        object : ChannelGateway.Route {
            override suspend fun newTask(peer: ChannelPeer, messageId: String, text: String) {
                check(store.destination()?.mode == WechatMode.Phone) { "请先选择微信会话" }
                conversations.requireContinuable(peer.threadId)
                TaskService.startChannel(context, peer, messageId, text)
            }

            override suspend fun answer(threadId: String, askId: String, text: String): Boolean =
                app.taskState.run(threadId)?.answerFromChannel(text, askId) == true

            override suspend fun confirm(threadId: String, askId: String, choice: ConfirmChoice) = false
            override suspend fun stop(runId: RunId) = TaskService.cancel(context, runId.value)
            override suspend fun cancelAsk(threadId: String) {
                val run = app.taskState.run(threadId) ?: return
                run.activeAsk?.askId?.let(run::cancelAsk)
            }
        })

    val channel: WechatChannel = WechatChannel(store, api,
        activeAsk = ::activeAsk,
        imageFiles = androidWechatImages(context, api),
        imageFailureText = { tr(R.string.wechat_image_receive_failed) },
        reportImageFailure = ::reportImageFailure,
        computerMessage = { if (!changingBinding) computerBridge.start(scope) },
        controlMessage = ::handleCommand)

    private suspend fun reportImageFailure(peer: ChannelPeer, notice: Delivery.Notice) {
        app.outbox.deliver(channel, peer, notice)
    }
    private var registration: AutoCloseable? = null
    private var monitor: Job? = null
    private val network = WechatNetwork(context) { restartMonitor() }
    private val _state = MutableStateFlow<WechatConnectionState>(
        if (store.account() == null) WechatConnectionState.NeedsBinding else WechatConnectionState.Off)
    val state: StateFlow<WechatConnectionState> = _state.asStateFlow()
    val allowUnlock: StateFlow<Boolean> = store.allowUnlock

    private fun publishConnectionState() {
        if (!store.enabled() || store.account() == null) return
        val computer = store.destination()?.mode == WechatMode.Computer
        val failure = pollFailure ?: computerFailure.takeIf { computer }
        _state.value = when {
            failure != null -> WechatConnectionState.Failed(failure)
            wechatReady && (!computer || computerReady) -> WechatConnectionState.Connected
            else -> WechatConnectionState.Connecting
        }
    }

    fun channelFor(id: String) = channel.takeIf { id == WechatChannel.ID }
    fun acknowledge(messageId: String) = store.acknowledge(messageId)

    @Synchronized fun sync(): Boolean {
        if (FeatureFlags.get(context).quitRequested()) return false
        if (changingBinding) return store.enabled() && store.account() != null
        val account = store.account()
        if (!store.enabled() || account == null) {
            _state.value = WechatConnectionState.NeedsBinding.takeIf { account == null } ?: WechatConnectionState.Off
            return false
        }
        if (store.destination() == null) {
            _state.value = WechatConnectionState.Failed("请先为微信选择手机或电脑会话")
            return false
        }
        if (registration == null) {
            owners.bind(ChannelPeer(WechatChannel.ID, account.ownerId, ""))
            registration = gateway.start(channel)
        }
        network.start()
        computerBridge.start(scope)
        if (monitor?.isActive != true) {
            _state.value = WechatConnectionState.Connecting
            monitor = scope.launch { monitorLoop() }
        }
        return true
    }

    @Synchronized fun stop() {
        computerBridge.stop()
        wechatReady = false
        computerReady = false
        pollFailure = null
        computerFailure = null
        monitor?.cancel()
        monitor = null
        registration?.close()
        registration = null
        network.stop()
        _state.value = if (store.account() == null) WechatConnectionState.NeedsBinding else WechatConnectionState.Off
    }

    fun ensureRunning() {
        if (FeatureFlags.get(context).quitRequested() || !store.enabled() || store.account() == null) return
        _state.value = WechatConnectionState.Connecting
        runCatching { context.startForegroundService(Intent(context, WechatService::class.java)) }
            .onFailure { _state.value = WechatConnectionState.Failed(it.message ?: it::class.simpleName.orEmpty()) }
    }

    fun setEnabled(enabled: Boolean) {
        if (enabled) {
            check(store.account() != null) { "Bind WeChat before enabling it" }
            check(store.destination() != null) { "请先选择微信会话" }
        }
        store.setEnabled(enabled)
        if (enabled) ensureRunning() else {
            context.stopService(Intent(context, WechatService::class.java))
            stop()
        }
    }

    fun setUnlockAllowed(allowed: Boolean) {
        check(!allowed || store.destination()?.mode == WechatMode.Phone) { "仅手机模式支持解锁授权" }
        store.setUnlockAllowed(allowed)
    }

    private fun checkCanSwitch(target: WechatBinding) {
        val old = store.destination()
        if (old == target) return
        check(store.pending().isEmpty() && store.commandReplies().isEmpty() && store.computerExchange() == null && !computerBridge.busy) {
            "当前微信会话还有待处理消息或电脑任务，请完成后再切换。聊天记录会保留。"
        }
        check(old == null || old.conversationId !in app.taskState.activeConversations.value) {
            "原手机会话的任务尚未结束，请完成后再切换绑定"
        }
        check(old == null || app.runStore.all().none { it.channelPeer?.channelId == WechatChannel.ID &&
            it.threadId == old.conversationId && it.phase != jensen.poem.core.run.RunPhase.Ended &&
            it.phase != jensen.poem.core.run.RunPhase.Interrupted }) { "原微信会话仍有排队或运行中的任务，请完成后再切换" }
        check(old == null || app.outbox.records().none { it.peer.channelId == WechatChannel.ID &&
            it.peer.threadId == old.conversationId && (it.state == jensen.poem.core.run.DeliveryState.Pending ||
                it.state == jensen.poem.core.run.DeliveryState.Attempting) }) {
            "原会话还有未确认送达的微信回复，请先处理发送状态后再切换"
        }
    }

    /** Validate before committing; never erase/copy history when continuing a conversation. */
    suspend fun prepareBinding(target: WechatBinding): WechatBinding = withContext(Dispatchers.IO) {
        when (target.mode) {
            WechatMode.Phone -> {
                if (target.allowEmpty) conversations.reserveConversation(target.conversationId)
                conversations.requireContinuable(target.conversationId)
            }
            WechatMode.Computer -> {
                check(target.computerAccount == computers.modelAccountKey()) { "Poem 登录账号已改变，请重新选择" }
                computers.openWechatChat(target.conversationId).use { check(it.ownsAccount()) }
            }
        }
        target.copy(allowEmpty = false)
    }

    suspend fun bindConversation(target: WechatBinding) = bindingLock.withLock {
        val prepared = prepareBinding(target)
        checkCanSwitch(prepared)
        changingBinding = true
        try {
            monitor?.cancelAndJoin()
            monitor = null
            computerBridge.stopAndJoin()
            checkCanSwitch(prepared)
            store.bindConversation(prepared)
        } finally {
            changingBinding = false
            if (store.enabled()) { restartMonitor(); computerBridge.start(scope); ensureRunning() }
        }
    }

    /** Runs inside the poller: never cancel/join the monitor from its own callback. */
    private suspend fun handleCommand(messageId: String, peer: ChannelPeer, text: String, account: WechatAccount): Boolean = bindingLock.withLock {
        val command = WechatCommands.parse(text) ?: return@withLock false
        if (command.name == "native-control" && store.destination()?.mode != WechatMode.Computer) return@withLock false
        if (command.name == "desktop" && store.destination()?.mode == WechatMode.Computer) {
            try {
                val forwarded = WechatCommands.forwarded(text)
                if (jensen.poem.happy.link.SlashCommands.liveControl(forwarded.orEmpty()) == null) return@withLock false
            }
            catch (_: IllegalArgumentException) { /* Save a usage reply below. */ }
        }
        try {
            check(store.accepts(peer, account)) { "微信账号或绑定已改变" }
            var target: WechatBinding? = null
            var choices: List<WechatBinding>? = null
            val reply = when (command.name) {
                "native-control", "desktop" -> {
                    check(store.destination()?.mode == WechatMode.Computer) { "请先 /computer 选择电脑会话" }
                    val forwarded = if (command.name == "desktop") WechatCommands.forwarded(text) else text
                    val control = requireNotNull(jensen.poem.happy.link.SlashCommands.liveControl(forwarded.orEmpty())) { "用法：/desktop 命令 [参数]" }
                    val destination = checkNotNull(store.destination())
                    check(destination.computerAccount == computers.modelAccountKey()) { "Poem 登录账号已改变，请重新选择电脑会话" }
                    val result = computers.callComputer("slash.control", kotlinx.serialization.json.buildJsonObject {
                        put("id", kotlinx.serialization.json.JsonPrimitive(destination.conversationId))
                        put("command", kotlinx.serialization.json.JsonPrimitive(control.first))
                        put("args", kotlinx.serialization.json.JsonPrimitive(control.second))
                    })
                    (result["output"] as? kotlinx.serialization.json.JsonPrimitive)?.content ?: "命令已执行"
                }
                "help" -> WechatCommands.help
                "status" -> store.destination()?.let { "当前：${modeLabel(it.mode)}模式\n${it.title}\nID：${it.conversationId}\n使用 /sessions 查看会话，/phone 或 /computer 切换模式。" } ?: "尚未选择会话"
                "sessions", "chats" -> {
                    val args = command.arguments.split(Regex("\\s+")).filter { it.isNotBlank() }.toMutableList()
                    val mode = args.firstOrNull()?.let(WechatCommands::mode)?.also { args.removeAt(0) }
                    if (args.firstOrNull() in listOf("all", "全部")) args.removeAt(0)
                    val page = args.firstOrNull()?.toIntOrNull()?.also { args.removeAt(0) } ?: 1
                    val result = commandSessions(mode, page, args.joinToString(" "))
                    choices = result.first; result.second
                }
                "switch", "phone", "computer", "mode" -> {
                    var selection = command.arguments.trim()
                    val mode = when (command.name) {
                        "phone" -> WechatMode.Phone
                        "computer" -> WechatMode.Computer
                        "mode" -> {
                            val parts = selection.split(Regex("\\s+"), limit = 2)
                            selection = parts.getOrElse(1) { "" }
                            requireNotNull(WechatCommands.mode(parts[0])) { "用法：/mode phone 或 /mode computer" }
                        }
                        else -> null
                    }
                    val number = selection.toIntOrNull()
                    target = when {
                        selection.isEmpty() && mode != null -> store.lastBinding(mode)
                        number != null -> store.commandChoices().getOrNull(number - 1)?.also {
                            require(mode == null || it.mode == mode) { "该序号属于另一模式，请重新查看会话列表" }
                        } ?: error("序号无效，请先 /sessions 查看列表")
                        selection.isNotEmpty() -> store.commandChoices().firstOrNull { it.conversationId == selection && (mode == null || it.mode == mode) }
                            ?: WechatBinding(mode ?: store.destination()?.mode ?: WechatMode.Phone, selection, selection,
                                computers.modelAccountKey().takeIf { (mode ?: store.destination()?.mode) == WechatMode.Computer })
                        else -> error("用法：/switch 序号或完整会话ID")
                    }
                    if (target == null) {
                        val result = commandSessions(checkNotNull(mode), 1, "")
                        choices = result.first
                        "首次使用此模式，请选择会话：\n${result.second}"
                    } else {
                        val prepared = prepareBinding(checkNotNull(target))
                        checkCanSwitch(prepared)
                        changingBinding = true
                        computerBridge.stopAndJoin()
                        checkCanSwitch(prepared)
                        target = prepared
                        "已切换到${modeLabel(prepared.mode)}模式\n${prepared.title}\nID：${prepared.conversationId}\n后续消息继续此会话，原聊天记录保留。"
                    }
                }
                "commands" -> {
                    val args = command.arguments.split(Regex("\\s+"), limit = 2)
                    val page = args.firstOrNull()?.toIntOrNull() ?: 1
                    require(page in 1..10000) { "页码须大于 0" }
                    val query = if (args.firstOrNull()?.toIntOrNull() != null) args.getOrElse(1) { "" } else command.arguments
                    val result = computers.callComputer("slash.list", kotlinx.serialization.json.buildJsonObject {
                        store.lastBinding(WechatMode.Computer)?.takeIf { it.computerAccount == computers.modelAccountKey() }?.let { put("id", kotlinx.serialization.json.JsonPrimitive(it.conversationId)) }
                    })
                    val catalog = jensen.poem.happy.link.SlashCommand.parseAll(result["commands"]).orEmpty()
                        .filter { it.name.contains(query, true) || it.description.contains(query, true) || it.aliases.any { alias -> alias.contains(query, true) } }
                    val pages = ((catalog.size + 7) / 8).coerceAtLeast(1)
                    require(page <= pages) { "命令只有 $pages 页" }
                    "电脑原生命令 $page/$pages（共 ${catalog.size} 条）\n" + catalog.drop((page - 1) * 8).take(8).joinToString("\n") {
                        "/${it.name}" + it.aliases.joinToString(" /", prefix = if (it.aliases.isEmpty()) "" else "（/", postfix = if (it.aliases.isEmpty()) "" else "）") + " — ${it.description.take(120)}"
                    } + "\n/commands ${page + 1} $query 查看下一页；/desktop 命令 可调用重名原生命令。"
                }
                else -> error("未知 Poem 管理命令，请使用 /poem help")
            }
            store.completeCommand(messageId, peer, reply, account, target, choices)
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) {
            if (store.accepts(peer, account)) store.completeCommand(messageId, peer, "命令未执行：${e.message ?: "请稍后重试"}\n/poem help 查看帮助", account)
            else throw e
        } finally {
            changingBinding = false
            if (store.enabled()) computerBridge.start(scope)
        }
        true
    }

    private fun modeLabel(mode: WechatMode) = if (mode == WechatMode.Phone) "手机" else "电脑"

    private suspend fun commandSessions(mode: WechatMode?, page: Int, query: String): Pair<List<WechatBinding>, String> {
        require(page in 1..10000) { "页码须大于 0" }
        val count = 8
        val all = mutableListOf<Pair<WechatBinding, Long>>()
        if (mode != WechatMode.Computer) {
            conversations.list().filter { query.isBlank() || it.title.contains(query, true) || it.id.contains(query, true) }
                .sortedByDescending { it.updatedAt }.forEach { all += WechatBinding(WechatMode.Phone, it.id, it.title.ifBlank { "未命名会话" }) to it.updatedAt }
        }
        var warning = ""
        if (mode != WechatMode.Phone) try {
            val identity = computers.modelAccountKey()
            var cursor: String? = null
            val seen = mutableSetOf<String>()
            var computerCount = 0
            do {
                val result = computers.wechatChats(cursor, query)
                computerCount += result.first.size
                result.first.forEach { all += WechatBinding(WechatMode.Computer, it.agentId, it.title.ifBlank { "未命名会话" }, identity) to it.updatedAt }
                cursor = result.second
                if (cursor != null) check(seen.add(cursor)) { "电脑返回重复的分页，请重试" }
            } while (cursor != null && computerCount <= page * count)
            check(identity == computers.modelAccountKey()) { "Poem 账号已改变，请重新查看列表" }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { if (mode != null) throw e; warning = "\n电脑会话暂不可用：${e.message}" }
        all.sortByDescending { it.second }
        val offset = (page - 1) * count
        require(offset < all.size || page == 1) { "没有这一页会话，请重新 /sessions 查看" }
        val shown = all.drop(offset).take(count)
        val date = java.text.SimpleDateFormat("MM-dd HH:mm", java.util.Locale.getDefault())
        val body = shown.mapIndexed { i, (item, time) ->
            "${i + 1}. [${modeLabel(item.mode)}] ${item.title.take(70)}${if (store.destination()?.conversationId == item.conversationId && store.destination()?.mode == item.mode) "（当前）" else ""}\n   ${date.format(java.util.Date(time))} | ${item.conversationId}"
        }.joinToString("\n")
        val name = when (mode) { WechatMode.Phone -> "phone"; WechatMode.Computer -> "computer"; null -> "all" }
        val label = mode?.let(::modeLabel) ?: "全部"
        return shown.map { it.first } to ("${label}会话 · 第 $page 页（最近更新在前）\n${body.ifEmpty { "没有匹配会话，请在 App 或电脑上新建。" }}$warning\n/switch 1 继续列表中的会话" +
            if (all.size > page * count) "\n/sessions $name ${page + 1} $query 查看下一页" else "\n/sessions $name 1 搜索词 可搜索会话")
    }

    /** Explicit user retry: change only the result delivery, never the already accepted instruction. */
    suspend fun retryComputerReply() = bindingLock.withLock {
        changingBinding = true
        try {
            computerBridge.stopAndJoin()
            val exchange = checkNotNull(store.computerExchange()) { "没有等待回传的电脑回复" }
            check(exchange.replyText != null) { "电脑尚未返回结果，请稍后重试" }
            store.saveComputerExchange(exchange.copy(replyAttempt = exchange.replyAttempt + 1))
            if (!store.enabled()) store.setEnabled(true)
        } finally { changingBinding = false; computerBridge.start(scope); ensureRunning() }
    }

    suspend fun finishComputerWait() = bindingLock.withLock {
        changingBinding = true
        try {
            computerBridge.stopAndJoin()
            val current = checkNotNull(store.computerExchange()) { "当前没有等待中的电脑任务" }
            check(current.sent && current.replyText == null) { "结果已生成，请使用结果回传功能" }
            check(System.currentTimeMillis() - current.sentAt >= 30_000) { "消息刚刚发出，请等待至少 30 秒后再检查" }
            val target = checkNotNull(store.destination())
            check(target.computerAccount == computers.modelAccountKey()) { "请先恢复原 Poem 账号登录" }
            computers.openWechatChat(target.conversationId).use { live ->
                check(!live.initial.running && live.client.desktopQuestion(target.conversationId) == null) { "电脑任务仍在运行或等待作答，请先在原会话中处理" }
                check(live.ownsAccount()) { "Poem 账号已改变" }
            }
            // End only this listener's wait; remote history and all queued input remain untouched.
            store.acknowledge(current.messageId)
            store.saveComputerExchange(null)
        } finally { changingBinding = false; if (store.enabled()) computerBridge.start(scope) }
    }

    suspend fun startLogin(): WechatQrStart = withContext(Dispatchers.IO) { api.startLogin() }

    /** 调用方取消时只停止本次扫码等待，不影响已绑定账号的监听。 */
    suspend fun awaitLogin(qrcode: String, target: WechatBinding? = store.destination()): WechatAccount? {
        require(qrcode.isNotBlank()) { "Missing QR code key" }
        while (currentCoroutineContext().isActive) {
            val status = withContext(Dispatchers.IO) { api.pollLogin(qrcode) }
            status.account()?.let { account ->
                bindingLock.withLock {
                    val prepared = prepareBinding(checkNotNull(target) { "请先选择绑定会话" })
                    checkCanSwitch(prepared)
                    check(store.account()?.let { it.ownerId == account.ownerId && it.botId == account.botId } != false ||
                        (store.pending().isEmpty() && store.computerExchange() == null &&
                            store.destination()?.conversationId !in app.taskState.activeConversations.value)) {
                        "旧微信账号仍有未完成消息，请先处理后再更换账号"
                    }
                    changingBinding = true
                    try {
                        monitor?.cancelAndJoin()
                        monitor = null
                        computerBridge.stopAndJoin()
                        checkCanSwitch(prepared)
                        store.account()?.let { old -> owners.unbind(ChannelPeer(WechatChannel.ID, old.ownerId, "")) }
                        store.saveAccount(account)
                        store.bindConversation(prepared)
                        store.setEnabled(true)
                        owners.bind(ChannelPeer(WechatChannel.ID, account.ownerId, ""))
                    } finally { changingBinding = false; restartMonitor(); computerBridge.start(scope) }
                }
                ensureRunning()
                return account
            }
            if (status.status == "expired") return null
            if (status.status == "confirmed") throw IllegalStateException("Incomplete confirmed login response")
            if (status.status != "wait") delay(1_000)
        }
        return null
    }

    fun unbind() {
        context.stopService(Intent(context, WechatService::class.java))
        store.account()?.let { old -> owners.unbind(ChannelPeer(WechatChannel.ID, old.ownerId, "")) }
        stop()
        store.clear()
        _state.value = WechatConnectionState.NeedsBinding
    }

    @Synchronized private fun restartMonitor() {
        if (changingBinding || registration == null || !store.enabled()) return
        monitor?.cancel()
        monitor = scope.launch { monitorLoop() }
    }

    private suspend fun monitorLoop() {
        var failures = 0
        while (currentCoroutineContext().isActive && store.enabled()) {
            try {
                channel.pollOnce()
                failures = 0
                wechatReady = true
                pollFailure = null
                publishConnectionState()
            } catch (e: CancellationException) {
                throw e
            } catch (e: WechatHttpException) {
                if (e.httpCode == 401 || e.httpCode == 403) {
                    store.setEnabled(false)
                    _state.value = WechatConnectionState.NeedsBinding
                    context.stopService(Intent(context, WechatService::class.java))
                    return
                }
                failures++
                wechatReady = false
                pollFailure = e.message.orEmpty()
                publishConnectionState()
                delay(backoff(failures))
            } catch (e: Exception) {
                failures++
                Log.w(TAG, "WeChat polling failed", e)
                wechatReady = false
                pollFailure = e.message ?: e::class.simpleName.orEmpty()
                publishConnectionState()
                delay(backoff(failures))
            }
        }
    }

    private fun backoff(failures: Int) = min(30_000L, 1_000L * (1L shl (failures - 1).coerceAtMost(5)))

    companion object { private const val TAG = "PoemWechat" }
}

private class WechatNetwork(context: Context, private val changed: () -> Unit) {
    private val manager = context.getSystemService(ConnectivityManager::class.java)
    private var started = false
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = changed()
        override fun onLost(network: Network) = changed()
    }

    @Synchronized fun start() {
        if (started) return
        runCatching { manager.registerDefaultNetworkCallback(callback) }.onSuccess { started = true }
    }

    @Synchronized fun stop() {
        if (!started) return
        runCatching { manager.unregisterNetworkCallback(callback) }
        started = false
    }
}
