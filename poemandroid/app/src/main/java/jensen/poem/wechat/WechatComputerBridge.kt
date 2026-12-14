package jensen.poem.wechat

import android.content.Context
import jensen.poem.PoemApp
import jensen.poem.cap.sandbox.SandboxDirs
import jensen.poem.computer.WechatComputerConnection
import jensen.poem.core.agent.AttachmentLines
import jensen.poem.core.run.ChannelPeer
import jensen.poem.core.run.Delivery
import jensen.poem.core.run.DeliveryState
import jensen.poem.happy.link.Block
import jensen.poem.happy.link.ComputerLink
import jensen.poem.happy.link.Question
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import java.util.Base64
import jensen.poem.core.cap.wechat.WechatImages

/** Owns its connection independently of the chat screen. Input and reply progress survive process death. */
internal class WechatComputerBridge(
    private val context: Context,
    private val store: WechatStore,
    private val channel: () -> WechatChannel,
    private val failed: (String) -> Unit,
    private val connected: () -> Unit,
) {
    private val app get() = context.applicationContext as PoemApp
    private var job: Job? = null
    @Volatile private var question: Question? = null
    @Volatile var busy = false
        private set

    fun activeAsk(thread: String): Delivery.Ask? {
        if (store.destination()?.conversationId != thread) return null
        val q = question ?: return null
        if (q.isPermission || q.prompts.any { it.asksForSecret }) return null
        return Delivery.Ask("wechat-computer-question:${q.id}", thread, q.id, Delivery.Ask.Kind.Input, questionText(q))
    }

    @Synchronized fun start(scope: CoroutineScope) {
        if (job?.isActive == true || store.destination()?.mode != WechatMode.Computer) return
        job = scope.launch {
            var connection: WechatComputerConnection? = null
            var retryDelay = 3_000L
            try {
                while (isActive && store.enabled()) {
                    val target = store.destination()?.takeIf { it.mode == WechatMode.Computer } ?: break
                    try {
                        check(target.computerAccount == app.computers.modelAccountKey()) { "Poem 登录账号已改变，请登录原账号或重新选择微信会话。原会话未删除。" }
                        val readyReply = store.computerExchange()?.takeIf { it.replyText != null }
                        if (readyReply != null) {
                            deliverReply(readyReply)
                            connected()
                            delay(3_000)
                            continue
                        }
                        app.computers.ensureComputerOnline()
                        if (connection?.ownsAccount?.invoke() != true) {
                            connection?.close()
                            connection = app.computers.openWechatChat(target.conversationId)
                        }
                        val live = checkNotNull(connection)
                        check(live.ownsAccount()) { "Poem 账号已改变" }
                        val snapshot = live.client.desktopHistory(target.conversationId)
                        check(snapshot.verifiedOnline) { "电脑离线，微信消息已保留，连接恢复后继续" }
                        question = live.client.desktopQuestion(target.conversationId)
                        check(live.ownsAccount()) { "Poem 账号已改变，消息未转发" }
                        val currentQuestion = question
                        if (currentQuestion != null) {
                            val owner = store.account()?.ownerId ?: error("微信已解除绑定")
                            notify(ChannelPeer(WechatChannel.ID, owner, target.conversationId),
                                "question:${currentQuestion.id}", questionText(currentQuestion))
                        }
                        busy = snapshot.running || store.computerExchange() != null
                        var exchange = store.computerExchange()
                        if (exchange == null) {
                            val pending = store.pending().firstOrNull { !it.imageFailure &&
                                (currentQuestion == null || it.replyToAskId == currentQuestion.id) }
                            if (pending != null) {
                                if (pending.replyToAskId != null && pending.replyToAskId != currentQuestion?.id) {
                                    notify(pending.peer, "stale:${pending.messageId}", "原问题已结束，这条回答未作为新任务执行。请重新发送你的需求。")
                                    store.acknowledge(pending.messageId)
                                    delay(3_000)
                                    continue
                                }
                                // Never slip a new instruction into a run already being controlled on the computer.
                                val answering = currentQuestion != null && !currentQuestion.isPermission && currentQuestion.prompts.none { it.asksForSecret }
                                if ((!snapshot.running && currentQuestion == null) || answering) {
                                    val answers = if (answering) try {
                                        require(AttachmentLines.parse(pending.text).files.isEmpty()) { "此追问请使用文字回答，图片未发送到电脑，请在问题结束后重新发送" }
                                        answerValues(checkNotNull(currentQuestion), pending.text)
                                    } catch (e: IllegalArgumentException) {
                                        notify(pending.peer, "answer-format:${pending.messageId}", e.message ?: "请重新发送完整文字回答")
                                        store.acknowledge(pending.messageId)
                                        delay(3_000)
                                        continue
                                    } else emptyMap()
                                    exchange = WechatComputerExchange(pending.messageId, pending.peer,
                                        snapshot.messages.map { it.id }.toSet(), snapshot.messages.maxOfOrNull { millis(it.createdAt) } ?: 0L,
                                        answerTo = currentQuestion?.id,
                                        answerValues = answers)
                                    store.saveComputerExchange(exchange)
                                }
                            }
                        }
                        exchange?.let { current ->
                            if (!current.sent) {
                                val pending = store.pending().firstOrNull { it.messageId == current.messageId }
                                    ?: error("微信待发送记录缺失，已停止自动续聊")
                                val parsed = AttachmentLines.parse(pending.text)
                                check(live.ownsAccount() && store.accepts(pending.peer)) { "绑定已改变" }
                                if (current.answerTo != null) {
                                    // An answer may have reached the computer just before process death. If the
                                    // prompt is gone, never replay it as a fresh instruction or answer a new prompt.
                                    if (current.answerTo == question?.id) {
                                        check(parsed.files.isEmpty()) { "电脑追问请用文字回答" }
                                        live.client.answerQuestion(current.answerTo, buildJsonObject {
                                            current.answerValues.forEach { (id, values) -> put(id, values.joinToString(", ")) }
                                        })
                                    } else notify(current.peer, "answer-ended:${current.messageId}", "原电脑问题已处理或结束，正在继续检查原会话结果；不会把旧回答创建成新任务。")
                                } else {
                                    val images = readImages(pending.peer, parsed.files.map { it.first })
                                    val mode = live.chat.mode.value ?: error("电脑模型配置尚未就绪，稍后自动重试")
                                    live.chat.sendReliable(parsed.words, mode, images, "poem-wechat-${pending.messageId}")
                                }
                                store.saveComputerExchange(current.copy(sent = true, sentAt = System.currentTimeMillis()))
                                store.acknowledge(pending.messageId)
                            } else {
                                // A crash between the two writes above must not resend the accepted instruction.
                                store.acknowledge(current.messageId)
                                val q = question
                                if (q != null) {
                                    notify(current.peer, "question:${q.id}", questionText(q))
                                    val answer = store.pending().firstOrNull { !it.imageFailure && it.messageId != current.messageId && it.replyToAskId != null }
                                    if (answer != null && answer.replyToAskId != null) {
                                        if (answer.replyToAskId != q.id) {
                                            notify(answer.peer, "stale:${answer.messageId}", "原问题已结束，这条回答未作为新任务执行。请重新发送你的需求。")
                                            store.acknowledge(answer.messageId)
                                        } else if (!q.isPermission && q.prompts.none { it.asksForSecret }) {
                                            try {
                                                require(AttachmentLines.parse(answer.text).files.isEmpty()) { "此追问请使用文字回答，图片未发送到电脑，请在问题结束后重新发送" }
                                                val values = answerValues(q, answer.text)
                                                check(live.ownsAccount()) { "Poem 账号已改变" }
                                                live.client.answerQuestion(q.id, buildJsonObject { values.forEach { (id, value) -> put(id, value.joinToString(", ")) } })
                                                store.acknowledge(answer.messageId)
                                                question = null
                                            } catch (e: IllegalArgumentException) {
                                                notify(answer.peer, "answer-format:${answer.messageId}", e.message ?: "回答格式不完整，请重新发送")
                                                store.acknowledge(answer.messageId)
                                            }
                                        }
                                    }
                                }
                                if (!snapshot.running && q == null) {
                                    val messages = snapshot.messages.toMutableList()
                                    var page = snapshot
                                    val cursors = mutableSetOf<String>()
                                    // Recover every reply, even when the app was stopped for more than one history page.
                                    while (page.hasMore && messages.none { it.id in current.baselineIds || millis(it.createdAt) < current.floorTime }) {
                                        val cursor = page.nextCursor ?: error("电脑历史分页缺失，已保留续聊状态")
                                        check(cursors.add(cursor)) { "电脑历史分页重复" }
                                        page = live.client.desktopHistory(target.conversationId, cursor)
                                        check(page.verifiedOnline && !page.cursorInvalid) { "历史记录发生变化，请恢复电脑连接后重试" }
                                        messages.addAll(0, page.messages)
                                    }
                                    val replies = messages.distinctBy { it.id }.filter {
                                        it.role == "agent" && it.status != "command-control" && it.id !in current.baselineIds && millis(it.createdAt) >= current.floorTime
                                    }
                                    if (replies.isNotEmpty()) {
                                        val text = replies.map { it.text }.filter { it.isNotBlank() }.joinToString("\n\n")
                                            .ifBlank { "电脑任务已结束，请在 Poem 中查看工具执行结果和附件。" }
                                        // Freeze the reply before attempting the network send: a later history update
                                        // or process restart must not reuse the delivery id with different content.
                                        val ready = current.copy(replyText = text)
                                        store.saveComputerExchange(ready)
                                        deliverReply(ready)
                                    }
                                }
                            }
                        }
                        connected()
                        retryDelay = 3_000L
                    } catch (e: CancellationException) { throw e }
                    catch (e: Exception) {
                        failed(e.message ?: "电脑微信会话连接失败，消息已保留")
                        if (connection?.ownsAccount?.invoke() != true) { connection?.close(); connection = null }
                        retryDelay = (retryDelay * 2).coerceIn(15_000L, 120_000L)
                    }
                    if (app.computers.presence.value != ComputerLink.Online) {
                        // A heartbeat wakes the bridge immediately. Pending input and accepted tasks stay intact.
                        withTimeoutOrNull(retryDelay) { app.computers.presence.first { it == ComputerLink.Online } }
                    } else delay(retryDelay)
                }
            } finally { question = null; busy = false; connection?.close() }
        }
    }

    @Synchronized fun stop() { job?.cancel(); job = null; question = null }
    suspend fun stopAndJoin() { val old = job; stop(); old?.cancelAndJoin() }

    private suspend fun deliverReply(exchange: WechatComputerExchange) {
        val delivery = Delivery.Result("wechat-computer-result:${exchange.messageId}:${exchange.replyAttempt}",
            exchange.peer.threadId, checkNotNull(exchange.replyText))
        val record = app.outbox.deliver(channel(), exchange.peer, delivery)
        check(record.state == DeliveryState.Delivered) {
            "电脑回复已保存，微信回传未确认。可在下方重试回传；不会重新执行电脑任务。"
        }
        store.saveComputerExchange(null)
    }

    private suspend fun notify(peer: ChannelPeer, key: String, text: String) {
        val id = "wechat-computer:${peer.threadId}:$key"
        if (store.hasComputerNotice(id)) return
        val record = app.outbox.deliver(channel(), peer, Delivery.Notice(id, peer.threadId, text))
        if (record.state == DeliveryState.Delivered) store.rememberComputerNotice(id)
    }

    private fun readImages(peer: ChannelPeer, paths: List<String>): List<Block.Image> {
        require(paths.size <= WechatImages.MAX_IMAGES)
        val dirs = SandboxDirs(context)
        return paths.map { path ->
            require(path.startsWith("/workspace/inbox/"))
            val bytes = dirs.gate.openRead(dirs.workspace(jensen.poem.chat.WorkspaceResolver.resolveFor(context, peer.threadId)), path.removePrefix("/workspace/")).use { f ->
                require(f.size in 1..WechatImages.MAX_BYTES)
                f.read(0, f.size.toInt())
            }
            WechatImages.validate(bytes)
            val mime = when (path.substringAfterLast('.').lowercase()) { "png" -> "image/png"; "webp" -> "image/webp"; "gif" -> "image/gif"; else -> "image/jpeg" }
            Block.Image(mime, Base64.getEncoder().encodeToString(bytes))
        }
    }

    private fun questionText(q: Question): String = when {
        q.isPermission || q.prompts.any { it.asksForSecret } -> "电脑正在等待权限或敏感信息确认，请在 Poem 手机端或电脑端处理；微信消息不会自动批准。"
        else -> q.prompts.mapIndexed { index, p ->
            "${if (q.prompts.size > 1) "问题${index + 1}: " else ""}${p.question}" +
                p.options.takeIf { it.isNotEmpty() }?.joinToString("\n", prefix = "\n") { it.label }.orEmpty()
        }.joinToString("\n\n") + if (q.prompts.size > 1) "\n请逐行按「问题1: 回答」「问题2: 回答」回复。" else "\n直接回复文字即可继续此会话。"
    }

    private fun answerValues(q: Question, text: String): Map<String, List<String>> = q.prompts.mapIndexed { index, p ->
        val key = "问题${index + 1}"
        val value = if (q.prompts.size == 1) text.trim() else text.lines().firstOrNull { it.startsWith("$key:") || it.startsWith("$key：") }
            ?.substring(key.length + 1)?.trim().orEmpty()
        require(value.isNotBlank()) { "请按问题编号完整回答后重新发送" }
        p.id to if (p.multiSelect) value.split(',', '，').map { it.trim() }.filter { it.isNotEmpty() } else listOf(value)
    }.toMap()

    private fun millis(time: Long) = if (time in 1..9_999_999_999L) time * 1_000 else time
}
