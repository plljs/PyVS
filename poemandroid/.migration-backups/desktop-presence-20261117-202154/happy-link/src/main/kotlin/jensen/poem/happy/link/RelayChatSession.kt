package jensen.poem.happy.link

import jensen.poem.happy.crypto.AccountEncryption
import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.PayloadCipher
import jensen.poem.happy.crypto.decodeBase64
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

data class DesktopHistorySnapshot(val messages: List<Message>, val verifiedOnline: Boolean, val relaySeq: Long?, val running: Boolean, val hasMore: Boolean = false, val nextCursor: String? = null, val paginated: Boolean = false, val cursorInvalid: Boolean = false)

/** 中继上的一个会话(电脑端一次 `poem Androidlogin` 建一个)。数据密钥只在内存里。 */
class RelaySession(
    val id: String,
    val title: String,
    val host: String?,
    val path: String?,
    val active: Boolean,
    val updatedAt: Long,
    val needsYou: Boolean,
    /** 电脑 GUI 开的会话:提供会话管理、提问回答等电脑级方法。 */
    val desktop: Boolean = false,
    internal val cipher: PayloadCipher,
    internal val agentState: JsonObject?,
    val sequence: Long = 0,
) {
    /** 此信箱里每个等待中的弹窗属于哪个电脑会话。 */
    val waitingSessionIds: List<String> get() = RelayPermissions.waitingSessionIds(agentState)
}

/**
 * 手机在中继上的全部:会话列表,和每个会话的运行体。账号主密钥派生出内容密钥,
 * 每个会话自带一把数据密钥(用内容公钥封装)——这里拆开它,再用它解开元数据、消息和批准请求。
 */
class RelayClient(
    private val account: RelayAccount,
    private val http: RelayHttp,
    val connection: RelayConnection,
    private val scope: CoroutineScope,
    private val cache: RelayCache? = null,
) {
    private val encryption = AccountEncryption.create(decodeBase64(account.secret, Base64Variant.Url))
    private val chats = HashMap<String, RelayChatSession>()
    private val infos = HashMap<String, RelaySession>()
    private var recoverySynced = false
    private var pagingHost: String? = null
    private var pagingSupported = false

    val server: String get() = account.server

    /** 发消息时带的 `meta.model`(见 [ModelSync.metaModel]);由界面一侧设置,null 不带。 */
    @Volatile var modelMeta: () -> JsonObject? = { null }
    @Volatile var diag: (String) -> Unit = {}

    suspend fun cachedSessions(): List<RelaySession> {
        val saved = cache?.readSafe("sessions") ?: return emptyList()
        val list = (saved["sessions"] as? JsonArray).orEmpty().mapNotNull { (it as? JsonObject)?.let(::parse) }
        if (infos.isEmpty()) list.forEach { infos[it.id] = it }
        return list.sortedByDescending { it.updatedAt }
    }

    /** 最近的会话,新的在前。解不开的(别的账号、损坏的)跳过。 */
    suspend fun sessions(): List<RelaySession> {
        val saved = cache?.readSafe("sessions")
        val previous = (saved?.get("sessions") as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.associateBy { it.str("id") }
        val answer = if (cache == null) http.get(account.server, "/v1/sessions", account.token) else try {
            val response = http.post(account.server, "/v1/sessions/sync", account.token, buildJsonObject {
                put("known", buildJsonObject { previous.forEach { (id, row) -> row.str("revision")?.let { put(id!!, it) } } })
            })
            val merged = (response["sessions"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.map { row ->
                if ((row["notModified"] as? JsonPrimitive)?.content == "true") {
                    val old = previous[row.str("id")] ?: throw RelayException("Missing cached session")
                    JsonObject(old + row.filterKeys { it != "notModified" })
                } else row
            }
            JsonObject(response + ("sessions" to JsonArray(merged)))
        } catch (e: RelayException) {
            if (e.status == 404 || e.status == 405) http.get(account.server, "/v1/sessions", account.token)
            else if (e.status == null && saved != null) saved else throw e
        } catch (e: CancellationException) { throw e }
        catch (e: java.io.IOException) { saved ?: throw e }
        currentCoroutineContext().ensureActive()
        cache?.writeSafe("sessions", answer)
        if (!recoverySynced && answer.needsRecoverySync()) recoverySynced = syncRecoveryKey(http, account)
        val list = (answer["sessions"] as? JsonArray).orEmpty().mapNotNull { parse(it as? JsonObject ?: return@mapNotNull null) }
        // A transport may complete after cancellation; do not replace a newer request's cache.
        currentCoroutineContext().ensureActive()
        infos.clear()
        list.forEach { infos[it.id] = it }
        return list.sortedByDescending { it.updatedAt }
    }

    /**
     * 调电脑 GUI 提供的方法(会话增删改查、分支、回滚、回答提问)。
     * 方法挂在电脑那个 `desktop` 会话上;还没有这个会话(电脑没开 PoemAI)就是 [RelayException]。
     */
    suspend fun desktop(method: String, params: JsonObject = buildJsonObject {}): JsonObject {
        // 电脑重启后会留下好几个 desktop 会话:只有最近活跃的那个还在线,优先它(HashMap 无序,必须显式排序)
        if (connection.rejected.value) throw RelayException("Session revoked", 401)
        val host = pickHost() ?: run { sessions(); pickHost() }
            ?: throw RelayException("The computer is not running Poem")
        val reply = connection.rpc("${host.id}:$method", host.cipher.encryptToBase64(params))
        val result = reply.takeIf { it.isNotEmpty() }?.let { host.cipher.decryptFromBase64(it) } as? JsonObject
            ?: throw RelayException("Empty answer from the computer")
        (result["error"] as? JsonPrimitive)?.content?.let { throw RelayException(it, code = "desktop_error") }
        return result
    }

    suspend fun renameSession(id: String, title: String) { desktop("sessions.rename", buildJsonObject { put("id", id); put("title", title) }) }
    suspend fun deleteSession(id: String) { desktop("sessions.delete", buildJsonObject { put("id", id) }); cache?.removeSafe("desktop-history:$id") }
    suspend fun createSession(title: String? = null, workingDirectory: String? = null): JsonObject =
        desktop("sessions.create", buildJsonObject { title?.let { put("title", it) }; workingDirectory?.let { put("workingDirectory", it) } })
    /** 从某条消息开新分支(不给消息 id 就从末尾)。 */
    suspend fun forkSession(id: String, messageId: String? = null): JsonObject =
        desktop("sessions.fork", buildJsonObject { put("id", id); messageId?.let { put("messageId", it) } })
    /** 回滚到某条消息之前(那条和之后的都删掉)。 */
    suspend fun rollbackSession(id: String, messageId: String): JsonObject =
        desktop("sessions.rollback", buildJsonObject { put("id", id); put("messageId", messageId) })
    suspend fun desktopSessions(cursor: String? = null, query: String = "", sort: String = "recent", active: Boolean = false): JsonObject {
        val key = "desktop-sessions:v2:$query:$sort:$active:${cursor.orEmpty()}"
        val old = cache?.readSafe(key)
        fun params(known: Boolean) = buildJsonObject {
            put("limit", 20); cursor?.let { put("cursor", it) }; put("query", query); put("sort", sort); put("active", active)
            if (known) old?.str("revision")?.let { put("known", it) }
        }
        val response = try { desktop("sessions.list", params(true)) }
        catch (e: CancellationException) { throw e }
        catch (e: RelayException) { if (e.status == null && e.code != "desktop_error" && old != null) { pagingHost = pickHost()?.id; pagingSupported = old["paginated"].isTrue(); return old } else throw e }
        val answer = if (response["notModified"].isTrue()) old ?: desktop("sessions.list", params(false)) else response
        pagingHost = pickHost()?.id
        pagingSupported = answer["paginated"].isTrue()
        cache?.writeSafe(key, answer)
        return answer
    }

    /** 电脑 GUI 里的真实会话,新的在前。电脑没开 PoemAI(没有 desktop 会话)时是 null。 */
    var desktopNextCursor: String? = null
        private set
    var desktopHasMore: Boolean = false
        private set
    suspend fun desktopItems(cursor: String? = null, query: String = "", sort: String = "recent", active: Boolean = false): List<ComputerChatItem>? {
        val answer = try { desktopSessions(cursor, query, sort, active) } catch (e: RelayException) {
            if (e.message == "The computer is not running Poem") return null else throw e
        }
        desktopNextCursor = answer.str("nextCursor")
        desktopHasMore = answer["hasMore"].isTrue() && desktopNextCursor != null
        return (answer["sessions"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.mapNotNull { o ->
            val id = o.str("id") ?: return@mapNotNull null
            val updated = o.str("updated_at")?.let { runCatching { java.time.Instant.parse(it).toEpochMilli() }.getOrNull() }
                ?: o.str("updated_at")?.let { runCatching { java.time.OffsetDateTime.parse(it).toInstant().toEpochMilli() }.getOrNull() } ?: 0L
            val count = (o["message_count"] as? JsonPrimitive)?.content?.toIntOrNull() ?: -1
            ComputerChatItem(
                id, o.str("title")?.takeIf { it.isNotBlank() } ?: id, isBot = false, working = o.str("status") == "running", needsYou = false, updatedAt = updated,
                workDir = o.str("working_directory").orEmpty(), messageCount = count,
            )
        }.sortedByDescending { it.updatedAt }
    }

    /** 某个电脑会话的历史,整理成界面的消息。 */
    suspend fun desktopHistory(id: String, before: String? = null): DesktopHistorySnapshot {
        // Do not silently fall back to an old desktop's full-conversation response.
        if (pagingHost != pickHost()?.id || !pagingSupported) {
            desktopSessions()
            if (!pagingSupported) throw RelayException("请更新电脑端后使用按需同步，当前电脑版本不支持分页")
        }
        val key = "desktop-history:$id:page:${before ?: "latest"}"
        val old = cache?.readSafe(key)
        var verifiedOnline = true
        fun params(known: Boolean) = buildJsonObject {
            put("id", id); put("limit", 30); before?.let { put("before", it) }
            if (known) old?.str("revision")?.let { put("known", it) }
        }
        val response = try { desktop("sessions.messages", params(true)) }
        catch (e: CancellationException) { throw e }
        catch (e: RelayException) { if (e.status == null && e.code != "desktop_error" && old != null) { verifiedOnline = false; old } else throw e }
        val answer = if ((response["notModified"] as? JsonPrimitive)?.content == "true") old?.let { JsonObject(it + response.filterKeys { key -> key != "notModified" }) } ?: desktop("sessions.messages", params(false)) else response
        if (!answer["cursorInvalid"].isTrue()) cache?.writeSafe(key, answer)
        val messages = (answer["messages"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.mapNotNull { DesktopMessages.parse(it) }
        return DesktopHistorySnapshot(messages, verifiedOnline, answer.num("relaySeq"), answer["running"].isTrue(), answer["hasMore"].isTrue(), answer.str("nextCursor"), answer["paginated"].isTrue(), answer["cursorInvalid"].isTrue())
    }
    suspend fun answerQuestion(requestId: String, answers: JsonObject): JsonObject =
        desktop("question.answer", buildJsonObject { put("requestId", requestId); put("answers", answers) })

    /** A shared desktop mailbox can contain prompts from several GUI chats. Never answer another chat's prompt. */
    suspend fun desktopQuestion(sessionId: String): Question? {
        sessions()
        val state = pickHost()?.agentState ?: return null
        val requests = (state["requests"] as? JsonObject).orEmpty().filterValues { value ->
            val args = (value as? JsonObject)?.get("arguments") as? JsonObject
            args?.str("sessionId") == sessionId
        }
        return RelayPermissions.pending(JsonObject(state + ("requests" to JsonObject(requests))))
    }
    suspend fun cancelQuestion(requestId: String) { desktop("question.cancel", buildJsonObject { put("requestId", requestId) }) }

    private fun parse(o: JsonObject): RelaySession? {
        val id = o.str("id") ?: return null
        val key = o.str("dataEncryptionKey")?.let { encryption.decryptDataEncryptionKey(it) } ?: return null
        val cipher = encryption.dataKeyCipher(key)
        val meta = o.str("metadata")?.let { cipher.decryptFromBase64(it) } as? JsonObject
        val state = o.str("agentState")?.let { cipher.decryptFromBase64(it) } as? JsonObject
        val path = meta?.str("path")
        val title = meta?.str("name")?.takeIf { it.isNotBlank() }
            ?: path?.trimEnd('/', '\\')?.substringAfterLast('/')?.substringAfterLast('\\')?.takeIf { it.isNotBlank() }
            ?: id
        return RelaySession(
            id = id, title = title, host = meta?.str("host"), path = path,
            active = o["active"].isTrue(), updatedAt = o.num("updatedAt") ?: 0L,
            needsYou = RelayPermissions.pending(state) != null,
            desktop = meta?.get("desktop").isTrue(),
            cipher = cipher, agentState = state, sequence = o.num("seq") ?: 0L,
        )
    }

    /** 某个会话的运行体;同一个会话拿到同一个。先要列过会话([sessions])。 */
    fun chat(sessionId: String): RelayChatSession {
        // 侧栏列的是电脑 GUI 的会话:消息走电脑的 desktop 通道会话,并带上目标会话 id。
        // 电脑重启后会留下旧的 desktop 会话(没人监听),必须和 desktop() 一样挑"在线且最新"的那个。
        val host = pickHost()
        val info = infos[sessionId] ?: host ?: throw RelayException("Unknown session")
        val cached = chats[sessionId]
        // 缓存的运行体绑的是别的 desktop 会话(电脑重启过)就丢掉重建,否则消息发给没人收的旧会话
        if (cached != null && cached.sessionId == info.id) return cached
        cached?.stop()
        return RelayChatSession(info, account, http, connection, scope, target = sessionId.takeIf { info.desktop && it != info.id }, history = { desktopHistory(sessionId) }, olderHistory = { before -> desktopHistory(sessionId, before) }, modelMeta = { modelMeta() },
            rehost = { sessions(); pickHost() }, cache = cache,
            commandCatalog = { SlashCommand.parseAll(desktop("slash.list", buildJsonObject { if (info.desktop && sessionId != info.id) put("id", sessionId) })["commands"]).orEmpty() },
            controlCommand = { name, args -> desktop("slash.control", buildJsonObject { if (info.desktop && sessionId != info.id) put("id", sessionId); put("command", name); put("args", args) }) })
            .also { it.diag = diag; chats[sessionId] = it }
    }

    /** 电脑上当前在线的 desktop 会话:先看在线,再看最近更新。 */
    private fun pickHost(): RelaySession? =
        infos.values.filter { it.desktop }.sortedWith(compareByDescending<RelaySession> { it.active }.thenByDescending { it.updatedAt }).firstOrNull()

    fun close() {
        chats.values.forEach { it.stop() }
        chats.clear()
        connection.close()
    }
}

/**
 * 一个电脑会话:读历史、跟实时更新(断线后从最后的序号接着补)、发消息、批准权限、停止。
 * 状态都在 [ComputerChatReducer] 里,这里只做网络和并发。
 */
class RelayChatSession(
    initial: RelaySession,
    private val account: RelayAccount,
    private val http: RelayHttp,
    private val connection: RelayConnection,
    private val scope: CoroutineScope,
    private val clock: () -> Long = System::currentTimeMillis,
    private val newId: () -> String = ConversationApi::clientId,
    /** 要在电脑上哪个会话里说话;null 就是这个中继会话本身。 */
    private val target: String? = null,
    /** 读电脑会话的历史(有 [target] 时用)。 */
    private val history: (suspend () -> DesktopHistorySnapshot)? = null,
    /** 手机上选的电脑供应商/模型(`meta.model`);null = 不带,电脑用它当前激活的配置。 */
    private val modelMeta: () -> JsonObject? = { null },
    /** 重新挑当前在线的电脑信箱(电脑重启后旧信箱没人监听);null = 不换。 */
    private val rehost: (suspend () -> RelaySession?)? = null,
    private val cache: RelayCache? = null,
    private val olderHistory: (suspend (String) -> DesktopHistorySnapshot)? = null,
    private val commandCatalog: (suspend () -> List<SlashCommand>)? = null,
    private val controlCommand: (suspend (String, String) -> JsonObject)? = null,
) : ComputerChat {
    /** 当前挂靠的中继信箱;电脑重启后会换成新的在线信箱。 */
    @Volatile private var info: RelaySession = initial

    /** 这个运行体挂靠的中继会话(电脑上的 desktop 会话)id。 */
    val sessionId: String get() = info.id
    /** 诊断输出(默认丢弃,App 接到日志)。 */
    @Volatile var diag: (String) -> Unit = {}
    private val reducer = ComputerChatReducer()
    private var mapper = RelayMapper(target)
    private val lock = Mutex()
    private val flow = MutableStateFlow(reducer.state)
    private val linkFlow = MutableStateFlow(ComputerLink.Connecting)
    private var jobs = emptyList<Job>()
    @Volatile private var lastSeq = 0L
    private var eventGeneration = 0L
    private val ingestLock = Mutex()
    private val historyLock = Mutex()
    private var historyCursor: String? = null
    private val cachedEvents = ArrayList<JsonObject>()
    private var cacheFlush: Job? = null
    private var eventChunk = 0
    private var eventCacheHost: String? = null
    private var commandHistoryRefresh: Job? = null
    private fun eventsKey() = "relay-events:${info.id}:${target.orEmpty()}"

    private suspend fun restoreCachedEvents() {
        if (eventCacheHost == info.id) return
        eventCacheHost = info.id
        cachedEvents.clear()
        eventChunk = 0
        val key = eventsKey()
        val base = cache?.readSafe("$key:base")
        lastSeq = maxOf(lastSeq, base?.num("seq") ?: 0L)
        val saved = cache?.readSafe(key) ?: return
        val chunks = (saved["chunks"] as? JsonPrimitive)?.content?.toIntOrNull()?.takeIf { it in 1..4096 } ?: return
        for (i in 0 until chunks) {
            eventChunk = i
            cachedEvents.clear()
            val chunk = cache.readSafe("$key:$i") ?: break
            val events = (chunk["events"] as? JsonArray) ?: break
            for (event in events) {
                val row = event as? JsonObject ?: break
                ingest(row, persist = false)
            }
        }
    }

    private suspend fun persistEvent(message: JsonObject) {
        if (cache == null) return
        if (cachedEvents.size >= 128) {
            flushEventChunk()
            eventChunk++
            cachedEvents.clear()
        }
        cachedEvents += message
        if (cacheFlush?.isActive != true) {
            cacheFlush = scope.launch {
                delay(350)
                ingestLock.withLock { flushEventChunk(); cacheFlush = null }
            }
        }
    }

    private suspend fun flushEventChunk() {
        val cache = cache ?: return
        if (cachedEvents.isEmpty()) return
        val key = eventsKey()
        cache.writeSafe("$key:$eventChunk", buildJsonObject { put("events", JsonArray(cachedEvents.toList())) })
        cache.writeSafe(key, buildJsonObject { put("chunks", eventChunk + 1) })
    }

    // 电脑端不挑模型和权限档(它用自己的设置),这里给界面一个固定值,让输入栏可用
    private val modeFlow = MutableStateFlow<Mode?>(Mode("poem", "poem", "medium", null, "default"))

    override val mode: StateFlow<Mode?> = modeFlow.asStateFlow()
    override val state: StateFlow<ComputerChatState> = flow.asStateFlow()
    override val link: StateFlow<ComputerLink> = linkFlow.asStateFlow()

    override fun start() {
        if (jobs.any { it.isActive }) return
        jobs = listOf(
            scope.launch { run() },
            scope.launch {
                combine(connection.connected, connection.rejected) { up, rejected -> if (rejected) ComputerLink.Revoked else if (up) ComputerLink.Online else ComputerLink.Offline }
                    .collect { linkFlow.value = it }
            },
        )
    }

    override fun stop() {
        jobs.forEach { it.cancel() }
        jobs = emptyList()
        cacheFlush?.cancel()
        cacheFlush = null
        commandHistoryRefresh?.cancel(); commandHistoryRefresh = null
    }

    private suspend fun mutate(change: ComputerChatReducer.() -> ComputerChatState) {
        lock.withLock { flow.value = reducer.change() }
    }

    /** 重新读这个信箱最新的待处理提问/权限(进入对话晚于电脑触发、或错过了推送时,靠它补上)。 */
    override suspend fun refreshPending() {
        val fresh = try { rehost?.invoke() } catch (e: CancellationException) { throw e } catch (_: Exception) { null }
        if (fresh != null && fresh.id != info.id) switchHost(fresh)
        val host = info
        restoreCachedEvents()
        mutate { question(RelayPermissions.pending(host.agentState)?.withMore(host.agentState)) }
    }

    override suspend fun refreshCommands() {
        commandCatalog?.let { read -> val catalog = read(); mutate { commands(catalog) } }
    }

    private suspend fun run() {
        mutate { titled(info.title) }
        showCachedDesktopHistory()
        restoreCachedEvents()
        // 先订阅再补历史:补的时候到的更新不会丢(重复的按序号去掉)
        val live = scope.launch { connection.updates.collect { onUpdate(it) } }
        try {
            loadDesktopHistory()
            catchUp()
            refreshPending()
            // 重连后补上断线时错过的
            var wasUp = connection.connected.value
            connection.connected.collect { up ->
                if (up && !wasUp) runCatching { followHost(); loadDesktopHistory(); catchUp(); refreshPending() }
                wasUp = up
            }
        } finally {
            live.cancel()
        }
    }

    /** 目标是电脑 GUI 的会话时,先把它在电脑上的历史读进来;之后的实时消息接在后面。 */
    private suspend fun showCachedDesktopHistory() {
        target?.let { id ->
            val cached = cache?.readSafe("desktop-history:$id:page:latest")
            val messages = (cached?.get("messages") as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.mapNotNull { DesktopMessages.parse(it) }
            historyCursor = cached?.str("nextCursor")
            mutate { desktopPage(messages, cached?.get("hasMore").isTrue(), replace = false) }
        }
    }

    private suspend fun loadDesktopHistory() = historyLock.withLock {
        val read = history ?: return@withLock
        val generation = eventGeneration
        val snapshot = try { read() } catch (e: CancellationException) { throw e } catch (e: Exception) {
            // An unavailable/old computer must not trigger a full shared-mailbox history replay.
            if (target != null) lastSeq = maxOf(lastSeq, info.sequence)
            mutate { failed(describe(e)) }; return@withLock
        }
        ingestLock.withLock {
            historyCursor = snapshot.nextCursor
            val safe = snapshot.verifiedOnline && snapshot.relaySeq != null && generation == eventGeneration
            mutate {
                desktopPage(snapshot.messages, snapshot.hasMore, replace = safe && !snapshot.running)
                running(snapshot.running)
            }
            if (safe) {
                // The recent canonical page already covers the watermark; never replay the entire shared mailbox.
                lastSeq = maxOf(lastSeq, snapshot.relaySeq!!)
                cache?.writeSafe("${eventsKey()}:base", buildJsonObject { put("seq", lastSeq) })
            }
        }
    }

    /** 从最后见到的序号往后取,直到没有更多。 */
    private suspend fun catchUp() {
        var guard = 0
        var reset = false
        while (guard++ < MAX_PAGES) {
            val hostId = info.id
            val page = try {
                http.get(account.server, "/v3/sessions/$hostId/messages?after_seq=$lastSeq&limit=$PAGE", account.token)
            } catch (e: CancellationException) {
                throw e
            } catch (e: RelayException) {
                if (e.status == 401 || e.status == 403) linkFlow.value = ComputerLink.Revoked
                throw e
            }
            if (hostId != info.id) continue
            val serverSeq = page.num("sessionSeq")
            if (!reset && serverSeq != null && serverSeq < lastSeq) {
                reset = true
                cache?.removeSafe(eventsKey())
                cache?.removeSafe("${eventsKey()}:base")
                ingestLock.withLock { lastSeq = 0L; mapper = RelayMapper(target); cachedEvents.clear(); eventChunk = 0 }
                continue
            }
            val messages = (page["messages"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.sortedBy { it.num("seq") ?: 0L }
            for (m in messages) ingest(m)
            if (target == null) mutate { history(MessagesPage(emptyList(), false)) }
            if (page["hasMore"].isTrue().not() || messages.isEmpty()) return
        }
    }

    private suspend fun onUpdate(body: JsonObject) {
        when (body.str("t")) {
            "new-message" -> {
                if (body.str("sid") != info.id) return
                val message = body["message"] as? JsonObject ?: return
                val seq = message.num("seq") ?: return
                if (seq <= lastSeq) return
                // 序号不连续:中间漏了,整段补取
                if (seq > lastSeq + 1) {
                    runCatching { catchUp() }
                    return
                }
                ingest(message)
            }
            "update-session" -> {
                if (body.str("id") != info.id && body.str("sid") != info.id) return
                val raw = (body["agentState"] as? JsonObject)?.str("value") ?: return
                val state = info.cipher.decryptFromBase64(raw) as? JsonObject ?: return
                mutate { question(RelayPermissions.pending(state)?.withMore(state)) }
            }
        }
    }

    private suspend fun ingest(message: JsonObject, persist: Boolean = true) = ingestLock.withLock {
        val seq = message.num("seq") ?: return@withLock
        if (seq <= lastSeq) return@withLock
        val content = message["content"] as? JsonObject ?: return@withLock
        if (content.str("t") != "encrypted") return@withLock
        val plain = content.str("c")?.let { info.cipher.decryptFromBase64(it) }
            ?: throw RelayException("Message integrity check failed")
        lastSeq = seq
        eventGeneration++
        val id = message.str("localId") ?: message.str("id") ?: "m$seq"
        val fed = lock.withLock { mapper.feed(plain, id, message.num("createdAt") ?: clock()) }
        mutate {
            fed.messages.forEach { put(it) }
            fed.title?.takeIf { it.isNotBlank() }?.let { titled(it) }
            if (fed.running != null) running(fed.running) else state
        }
        if (target != null && fed.messages.any { it.role == "service" }) {
            // Native slash output is delivered as a service notice. Re-read the canonical
            // transcript so /clear and other history edits appear without reopening the page.
            commandHistoryRefresh?.cancel()
            commandHistoryRefresh = scope.launch {
                delay(350)
                try {
                    historyLock.withLock {
                        val snapshot = history?.invoke() ?: return@withLock
                        if (snapshot.verifiedOnline && !snapshot.running && !snapshot.cursorInvalid) {
                            historyCursor = snapshot.nextCursor
                            mutate { desktopPage(snapshot.messages, snapshot.hasMore, replace = true) }
                        }
                    }
                } catch (e: CancellationException) { throw e }
                catch (e: Exception) { diag("command history refresh failed: ${describe(e)}") }
            }
        }
        if (persist) persistEvent(message) else cachedEvents += message
    }

    override suspend fun loadOlder() {
        if (!historyLock.tryLock()) return
        try {
            val before = historyCursor ?: return
            val read = olderHistory ?: return
            mutate { loadingOlder(true) }
            val page = read(before)
            if (page.cursorInvalid) {
                mutate { failed("历史记录已在电脑上变更，请重新打开会话刷新") }
                return
            }
            if (page.hasMore && (page.nextCursor == null || page.nextCursor == before))
                throw RelayException("Invalid history cursor")
            historyCursor = page.nextCursor
            mutate { failureShown(); desktopPage(page.messages, page.hasMore, replace = false) }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { mutate { failed(describe(e)) } }
        finally { historyLock.unlock(); withContext(NonCancellable) { mutate { loadingOlder(false) } } }
    }

    override suspend fun send(text: String, mode: Mode, images: List<Block.Image>, id: String?) = sendWithFiles(text, mode, images, emptyList(), id)

    /** 发送前确认信箱还是在线的那个;换了就把订阅位置归零并补取新信箱的消息。 */
    private suspend fun followHost() {
        val next = try { rehost?.invoke() } catch (e: CancellationException) { throw e } catch (_: Exception) { null } ?: return
        if (next.id == info.id) return
        diag("host switched ${info.id} -> ${next.id}")
        switchHost(next)
        restoreCachedEvents()
        runCatching { loadDesktopHistory(); catchUp() }
    }

    private suspend fun switchHost(next: RelaySession) {
        ingestLock.withLock {
            flushEventChunk()
            cacheFlush?.cancel()
            cacheFlush = null
            info = next
            lastSeq = 0L
            mapper = RelayMapper(target)
            cachedEvents.clear()
            eventCacheHost = null
        }
    }

    override suspend fun sendWithFiles(text: String, mode: Mode, images: List<Block.Image>, files: List<OutgoingAttachment>, id: String?) {
        sendInternal(text, mode, images, files, id, reliable = false)
    }

    override suspend fun sendReliable(text: String, mode: Mode, images: List<Block.Image>, id: String) {
        sendInternal(text, mode, images, emptyList(), id, reliable = true)
    }

    private suspend fun sendInternal(text: String, mode: Mode, images: List<Block.Image>, files: List<OutgoingAttachment>, id: String?, reliable: Boolean) {
        followHost()
        val body = text.trim()
        if (body.isEmpty() && images.isEmpty() && files.isEmpty()) return
        val localId = id ?: newId()
        val control = if (images.isEmpty() && files.isEmpty()) SlashCommands.liveControl(body) else null
        if (control != null && controlCommand != null) {
            try {
                val result = controlCommand.invoke(control.first, control.second)
                val output = result.str("output") ?: "命令已执行"
                mutate { put(Message("control-$localId", "agent", clock(), listOf(Block.Text(output)))) }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { if (reliable) throw e else mutate { failed(describe(e)) } }
            return
        }
        val shown = images + listOfNotNull((body + files.joinToString("") { "\n[${it.name}]" }).trim().takeIf { it.isNotEmpty() }?.let { Block.Text(it) })
        mutate { optimistic(Message(localId, "user", clock(), shown, status = "pending")) }
        try {
            // 附件(图片和文件)端到端加密后分块传到中继 KV,消息里只带引用
            val outgoing = files + images.mapIndexedNotNull { i, img ->
                runCatching { OutgoingAttachment("image-${i + 1}.${img.mimeType.substringAfter('/', "jpg").substringBefore(';').ifEmpty { "jpg" }.replace("jpeg", "jpg")}", img.mimeType, java.util.Base64.getMimeDecoder().decode(img.data)) }.getOrNull()
            }
            val refs = if (outgoing.isEmpty()) emptyList() else AttachmentUploader(http, account, info.cipher).upload(outgoing)
            val sealed = info.cipher.encryptToBase64(buildJsonObject {
                put("role", "user")
                put("content", buildJsonObject {
                    put("type", "text"); put("text", body)
                    if (refs.isNotEmpty()) put("attachments", AttachmentUploader.refsJson(refs))
                })
                put("meta", buildJsonObject {
                    put("sentFrom", "poem-android")
                    modelMeta()?.let { put("model", it) }
                    target?.let { put("target", it) }
                })
            })
            val reply = http.post(account.server, "/v3/sessions/${info.id}/messages", account.token, buildJsonObject {
                put("messages", buildJsonArray {
                    // adminText:给服务器管理员查看的文本副本(正文 + 附件名),服务器加密保存
                    add(buildJsonObject {
                        put("content", sealed); put("localId", localId)
                        val adminText = (body + files.joinToString("") { "\n[${it.name}]" }).trim()
                        if (adminText.isNotEmpty()) put("adminText", "[用户] $adminText")
                    })
                })
            })
            diag("send ok relaySession=${info.id} target=$target reply=${reply.toString().take(200)}")
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            mutate { failed(describe(e)) }
            if (reliable) throw e
        }
    }

    override suspend fun abort() {
        try {
            // 先让电脑按会话停掉正在跑的任务(不论是手机还是电脑自己发起的);失败再退回旧的中继级停止信号
            val stopped = try {
                rpcResult("session.abort", buildJsonObject { target?.let { put("id", it) } })
                    ?.get("stopped")?.let { (it as? JsonPrimitive)?.content == "true" } ?: false
            } catch (e: CancellationException) { throw e } catch (e: Exception) { false }
            if (!stopped) rpc("abort", buildJsonObject {})
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            mutate { failed(describe(e)) }
        }
    }

    override suspend fun answer(questionId: String, answers: Map<String, List<String>>) {
        if (flow.value.question?.let { !it.isPermission } == true) {
            // 电脑上的提问:答案按问题原文,多选用逗号连起来
            try {
                rpc("question.answer", buildJsonObject {
                    put("requestId", questionId)
                    put("answers", buildJsonObject { answers.forEach { (q, v) -> put(q, v.joinToString(", ")) } })
                })
                mutate { question(null) }
                runCatching { refreshPending() }   // 队列里的下一个弹窗顶上来
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                mutate { question(null) }
                refreshPending()
                mutate { failed(describe(e)) }
            }
            return
        }
        val choice = answers[RelayPermissions.PROMPT]?.firstOrNull().orEmpty()
        val allow = choice == RelayPermissions.ALLOW || (choice in RelayPermissions.GUI_DECISIONS && choice != "deny")
        val pending = flow.value.question
        try {
            if (pending?.fromGui == true) {
                // 电脑 GUI 触发的权限请求:走 GUI 同一套决策(allow / deny),电脑上的弹窗会随之关闭。
                rpc("permission.answer", buildJsonObject {
                    put("requestId", questionId)
                    put("decision", if (choice in RelayPermissions.GUI_DECISIONS) choice else if (allow) "allow" else "deny")
                })
            } else {
                rpc("permission", buildJsonObject {
                    put("id", questionId)
                    put("approved", allow)
                    if (!allow) put("decision", "denied")
                })
            }
            mutate { question(null) }
            runCatching { refreshPending() }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // 对方已处理(电脑上先点了、超时了)时,电脑会回"过期":这张卡片已经没用,撤掉并重新读一遍真实状态。
            mutate { question(null) }
            refreshPending()
            mutate { failed(describe(e)) }
        }
    }

    /** 调电脑上注册的方法;应答里带 `error` 就是失败。 */
    private suspend fun rpc(method: String, params: JsonObject) { rpcResult(method, params) }

    /** 同 [rpc],并返回应答内容(没有应答体时为 null)。 */
    private suspend fun rpcResult(method: String, params: JsonObject): JsonObject? {
        val reply = connection.rpc("${info.id}:$method", info.cipher.encryptToBase64(params))
        val result = reply.takeIf { it.isNotEmpty() }?.let { info.cipher.decryptFromBase64(it) } as? JsonObject
        val error = (result?.get("error") as? JsonPrimitive)?.content
        if (error != null) throw RelayException(error)
        return result
    }

    override suspend fun failureShown() = mutate { failureShown() }

    private fun describe(e: Exception): String = e.message ?: e.javaClass.simpleName

    private companion object {
        const val PAGE = 500
        const val MAX_PAGES = 40
    }
}

private fun Question.withMore(state: JsonObject?): Question = copy(moreWaiting = (RelayPermissions.pendingCount(state) - 1).coerceAtLeast(0))
private fun JsonObject.str(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content
private fun JsonObject.num(key: String): Long? = (this[key] as? JsonPrimitive)?.takeIf { !it.isString }?.content?.toDoubleOrNull()?.toLong()
private fun JsonElement?.isTrue() = (this as? JsonPrimitive)?.takeIf { !it.isString }?.content == "true"
