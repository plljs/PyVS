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
import jensen.poem.core.wechat.WechatAccount
import jensen.poem.core.wechat.WechatApi
import jensen.poem.core.wechat.WechatHttpException
import jensen.poem.core.wechat.WechatQrStart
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
        computerMessage = { if (!changingBinding) computerBridge.start(scope) })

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
        check(store.pending().isEmpty() && store.computerExchange() == null && !computerBridge.busy) {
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
