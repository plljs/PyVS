package jensen.poem.happy.link

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** 电脑会话和电脑的连接状态,界面据此显示"重连中"之类。 */
enum class ComputerLink { Connecting, Online, Offline, Revoked }

/**
 * 一个电脑会话的运行体:读历史、跟事件流(断线按退避重连并从游标接着读)、发消息、停止、回答问题。
 * 状态都在 [ComputerChatReducer] 里,这里只做网络和并发;对外是 [state] 和 [link] 两个流。
 * 所有改 reducer 的地方都在 [lock] 里,事件流和用户操作不会互相踩。
 */
class ComputerChatSession(
    private val agentId: String,
    private val api: ConversationApi,
    private val events: suspend (after: String?) -> TransportStream,
    private val scope: CoroutineScope,
    private val clock: () -> Long = System::currentTimeMillis,
    private val newId: () -> String = ConversationApi::clientId,
    private val backoffMillis: (attempt: Int) -> Long = { attempt -> minOf(1_000L shl minOf(attempt, 3), 5_000L) },
) : ComputerChat {
    private val reducer = ComputerChatReducer()
    private val lock = Mutex()
    private val flow = MutableStateFlow(reducer.state)
    private val linkFlow = MutableStateFlow(ComputerLink.Connecting)
    private var job: Job? = null
    private var cursor: String? = null

    private val modeFlow = MutableStateFlow<Mode?>(null)

    /** 发消息用的模型和权限档(电脑给的);读到之前为 null,界面这时不让发。 */
    override val mode: StateFlow<Mode?> = modeFlow.asStateFlow()

    override val state: StateFlow<ComputerChatState> = flow.asStateFlow()
    override val link: StateFlow<ComputerLink> = linkFlow.asStateFlow()

    /** 开始读历史并跟事件流;已经开着就什么都不做。 */
    override fun start() {
        if (job?.isActive == true) return
        job = scope.launch { run() }
    }

    override fun stop() {
        job?.cancel()
        job = null
    }

    private suspend fun mutate(change: ComputerChatReducer.() -> ComputerChatState) {
        lock.withLock { flow.value = reducer.change() }
    }

    private suspend fun run() {
        var attempt = 0
        while (scope.isActive) {
            linkFlow.value = ComputerLink.Connecting
            try {
                refresh()
                follow { attempt = 0 }
            } catch (e: CancellationException) {
                throw e
            } catch (e: AgentConnectionException) {
                if (e.reason == AgentConnectionException.Reason.Revoked) {
                    linkFlow.value = ComputerLink.Revoked
                    return
                }
                linkFlow.value = ComputerLink.Offline
            } catch (_: Exception) {
                linkFlow.value = ComputerLink.Offline
            }
            delay(backoffMillis(attempt++))
        }
    }

    /** 启动信息、最新一页历史、未答的问题。重连后再来一遍,补上断线时错过的。 */
    private suspend fun refresh() {
        val boot = api.bootstrap(agentId)
        val page = api.messages(agentId)
        val question = api.question(agentId)
        // 已经读到的游标比启动信息里的新:重连时保留它,从那里接着读;只有第一次(还没有游标)才用启动信息的
        cursor = cursor ?: boot.cursor
        // 这个会话此刻的模型和权限档:发消息就用它。电脑启动信息里没有时,退回电脑配置里的默认值。
        val chosen = boot.mode ?: runCatching { api.catalog().defaults }.getOrNull()
        modeFlow.value = chosen ?: modeFlow.value
        mutate {
            bootstrap(boot)
            history(page)
            question(question)
        }
    }

    private suspend fun follow(connected: () -> Unit) {
        val stream = events(cursor)
        try {
            val parser = ServerSentEventParser()
            linkFlow.value = ComputerLink.Online
            connected()
            while (true) {
                val bytes = stream.read() ?: break
                for (frame in parser.append(bytes)) {
                    val event = frame.toAgentEvent() ?: continue
                    event.cursor?.let { cursor = it }
                    if (event.type == AgentEvent.HELLO) {
                        // 游标被电脑丢掉(gap):整页重读,不然会漏消息
                        if (AgentHello.of(event).gap) refresh()
                        continue
                    }
                    // 只管这个会话的事件;不带会话的(如连接级事件)也放过
                    val about = event.agentId
                    if (about != null && about != agentId) continue
                    mutate { event(event) }
                }
            }
        } finally {
            stream.close()
        }
    }

    /** 更早的一页历史;没有更多时什么都不做。失败记进 [ComputerChatState.failure]。 */
    override suspend fun loadOlder() {
        val before = lock.withLock { reducer.state.messages.firstOrNull()?.runId } ?: return
        if (!flow.value.hasMore) return
        try {
            val page = api.messages(agentId, before = before)
            mutate { history(page, older = true) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            mutate { failed(describe(e)) }
        }
    }

    /**
     * 发一条消息:先在界面上显示(发送中),再发给电脑;电脑的 `message.created` 回来后换成真的。
     * 同一个 [id] 再发是同一条消息,所以失败后重试不会重复。
     */
    override suspend fun send(text: String, mode: Mode, images: List<Block.Image>, id: String?) {
        val id = id ?: newId()
        val body = text.trim()
        if (body.isEmpty() && images.isEmpty()) return
        val command = if (images.isEmpty()) SlashCommands.invocation(body, state.value.slashCommands) else null
        if (command != null) {
            try {
                val result = api.invokeCommand(agentId, command.command.name, command.arguments, mode)
                result.slashCommands?.let { catalog -> mutate { commands(catalog) } }
                refresh()
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { mutate { failed(describe(e)) } }
            return
        }
        mutate {
            optimistic(Message(id, "user", clock(), buildList {
                if (body.isNotEmpty()) add(Block.Text(body))
                addAll(images)
            }, status = "pending"))
        }
        try {
            api.send(agentId, id, body, images, mode)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            mutate { failed(describe(e)) }
        }
    }

    /** 停止这一轮。 */
    override suspend fun abort() {
        try {
            api.abort(agentId)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            mutate { failed(describe(e)) }
        }
    }

    /**
     * 回答等着的问题(权限批准也是回答:选"允许"或"拒绝"那个选项)。
     * 先答先赢:别处已经答了会得到 409,这时不当成失败,卡片由 `question.updated` 收起。
     */
    override suspend fun answer(questionId: String, answers: Map<String, List<String>>) {
        try {
            api.answer(agentId, questionId, answers)
            mutate { question(null) }
        } catch (e: CancellationException) {
            throw e
        } catch (e: ConversationApiException) {
            if (e.status == 409) mutate { question(null) } else mutate { failed(describe(e)) }
        } catch (e: Exception) {
            mutate { failed(describe(e)) }
        }
    }

    override suspend fun failureShown() = mutate { failureShown() }

    override suspend fun refreshCommands() {
        val boot = api.bootstrap(agentId)
        boot.slashCommands?.let { catalog -> mutate { commands(catalog) } }
    }

    private fun describe(e: Exception): String = when (e) {
        is ConversationApiException -> e.message ?: "Request failed (${e.status})"
        is AgentConnectionException -> e.reason.message
        else -> e.message ?: e.javaClass.simpleName
    }
}
