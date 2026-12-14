package jensen.poem.computer

import jensen.poem.happy.link.AccountApi
import jensen.poem.happy.link.AgentClient
import jensen.poem.happy.link.AgentConnectionCredentials
import jensen.poem.happy.link.AgentConnectionException
import jensen.poem.happy.link.Captcha
import jensen.poem.happy.link.CaptchaAnswer
import jensen.poem.happy.link.ComputerChat
import jensen.poem.happy.link.ComputerLink
import jensen.poem.happy.link.ComputerChatItem
import jensen.poem.happy.link.ComputerChatSession
import jensen.poem.happy.link.ComputerHome
import jensen.poem.happy.link.ConversationApi
import jensen.poem.happy.link.DeviceIds
import jensen.poem.happy.link.DeviceInfo
import jensen.poem.happy.link.OkRelayHttp
import jensen.poem.happy.link.RelayAccount
import jensen.poem.happy.link.RelayClient
import jensen.poem.happy.link.RelayConnection
import jensen.poem.happy.link.RelayException
import jensen.poem.happy.link.RelayPermissions
import jensen.poem.happy.link.RelayHttp
import jensen.poem.happy.link.RelayLogin
import jensen.poem.happy.link.RequestCategory
import jensen.poem.happy.link.isTokenRejected
import jensen.poem.happy.link.Transport
import jensen.poem.happy.link.WireDesktopBootstrap
import jensen.poem.happy.link.agentTransport
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.util.UUID

/** 侧栏顶部选的是手机(Poem 本机的 Agent)还是电脑(Happy 上的 Agent)。 */
enum class Side { Phone, Computer }

/** 电脑列表此刻的状态。 */
sealed interface ComputerList {
    /** 一台电脑都没配过:先扫码配对。 */
    data object NotPaired : ComputerList
    data object Loading : ComputerList
    /** 电脑那边撤销了这台手机:要重新配对。 */
    data object Revoked : ComputerList
    /** 连不上(离线、电脑关机):会自动重试,界面只说在重连。 */
    data object Offline : ComputerList
    data class Ready(val items: List<ComputerChatItem>, val hasMore: Boolean = false, val loadingMore: Boolean = false, val failure: String? = null) : ComputerList
}

/**
 * 手机/电脑切换和电脑连接的唯一入口。持有已配对电脑的存储、当前电脑的会话列表,
 * 并按需创建每个会话的运行体(同一个会话重复打开拿到同一个)。
 * 传输按电脑创建一次、复用,切走电脑或解除配对时关掉。
 */
class ComputerHub(
    private val store: ComputerStore,
    private val scope: CoroutineScope,
    private val sideStore: SideStore,
    private val makeTransport: (AgentConnectionCredentials) -> Transport = { agentTransport(it.address, it.port, it.publicUrl, it.tailcatAvailable != false) },
    private val deviceName: String = android.os.Build.MODEL ?: "Android",
    private val retryMillis: Long = 5_000,
    private val relayHttp: RelayHttp = OkRelayHttp(),
    /** "电脑"对话的模型设置(电脑同步来的供应商、手机上的修改、选择);和手机本地的 ProviderStore 无关。 */
    private val modelsStore: ComputerModelsStore = ComputerModelsStore.inMemory(),
    private val clock: () -> Long = System::currentTimeMillis,
    private val makeConnection: (RelayAccount, CoroutineScope) -> RelayConnection = { account, scope ->
        RelayConnection(account, scope, diag = { android.util.Log.w("PoemRelay", it) })
    },
    private val relayDiagnostic: (String, Exception?) -> Unit = { message, error ->
        if (error == null) android.util.Log.i("PoemRelay", message)
        else android.util.Log.w("PoemRelay", message, error)
    },
) {
    private val sideFlow = MutableStateFlow(sideStore.side)
    private val listFlow = MutableStateFlow<ComputerList>(initialList())
    private val presenceFlow = MutableStateFlow(ComputerLink.Connecting)
    /** Relay connectivity is not desktop availability. Account APIs do not depend on this state. */
    val presence: StateFlow<ComputerLink> = presenceFlow.asStateFlow()
    private var presenceWatch: Job? = null
    private var forcePresenceRefresh = false
    private var listJob: Job? = null
    private val listPageLock = Mutex()
    private var listCursor: String? = null
    private var listAppended = false
    private var listQuery = ""
    private var listSort = "recent"
    private var listActive = false
    private var listGeneration = 0L
    private var moreJob: Job? = null
    private var client: Pair<String, AgentClient>? = null
    private val sessions = HashMap<String, ComputerChat>()
    private var transport: Pair<String, Transport>? = null
    private var relay: RelayClient? = null
    private var relayAccountSnapshot: RelayAccount? = null

    /** 已登录的中继账号（只读）；插件市场用它的令牌提交评论，并只发给同源的市场。未登录返回 null。 */
    fun relayAccountOrNull(): RelayAccount? = store.relayAccount()

    private val modelSyncLock = Any()
    private var modelSyncRequest: Any? = null
    private val loginLock = Any()
    private var loginRequest: Any? = null

    init {
        // Capture ownership before HTTP starts; a later login cannot inherit an old response.
        (relayHttp as? OkRelayHttp)?.prepareTokenRenewal = prepare@{ server, token ->
            val snapshot = store.captureRelayAccount()?.takeIf {
                it.account.server == server && it.account.token == token
            } ?: return@prepare null
            val accept: (String) -> Unit = { renewed ->
                if (store.renewRelayToken(snapshot, renewed)) relayDiagnostic("token renewed", null)
            }
            accept
        }
    }
    /** 给"电脑要你处理"发系统通知;由 App 设置(测试里为 null)。 */
    @Volatile var notifier: ComputerNeedsYouNotifier? = null

    val side: StateFlow<Side> = sideFlow.asStateFlow()
    val list: StateFlow<ComputerList> = listFlow.asStateFlow()

    private val computersFlow = MutableStateFlow<List<jensen.poem.happy.link.ComputerInfo>>(emptyList())
    /** 中继账号下的全部电脑(在线的在前),供电脑列表选择。 */
    val relayComputers: StateFlow<List<jensen.poem.happy.link.ComputerInfo>> = computersFlow.asStateFlow()
    private val selectedFlow = MutableStateFlow(store.selectedComputer)
    /** 当前选中的电脑 key;null = 还没选/自动。 */
    val selectedComputer: StateFlow<String?> = selectedFlow.asStateFlow()

    /** 切换要控制的电脑:之后的会话列表、新建、聊天都发往它。 */
    fun selectRelayComputer(key: String) {
        if (selectedFlow.value == key) return
        store.selectedComputer = key
        selectedFlow.value = key
        relay?.selectedComputer = key
        sessions.values.forEach { it.stop() }
        sessions.clear()
        listFlow.value = ComputerList.Loading
        manualRefresh()
    }

    private fun syncComputers(client: RelayClient) {
        val all = client.computers()
        computersFlow.value = all
        val chosen = selectedFlow.value
        // 没选过,或选中的电脑已从账号里消失:落到第一台(在线优先)
        if ((chosen == null || all.none { it.key == chosen }) && all.isNotEmpty()) {
            val pick = all.first().key
            store.selectedComputer = pick
            selectedFlow.value = pick
        }
        client.selectedComputer = selectedFlow.value
    }

    private val refreshingFlow = MutableStateFlow(false)
    /** 用户点了刷新、结果还没回来(成功、离线、失效任一都会结束)。给刷新按钮转圈用。 */
    val refreshing: StateFlow<Boolean> = refreshingFlow.asStateFlow()
    private var refreshTimeout: Job? = null

    /** 已配对的电脑(给"换电脑"之类用)。 */
    fun computers(): List<Computer> = store.list()
    val openComputer: Computer? get() = store.openId?.let { id -> store.list().firstOrNull { it.id == id } }

    fun select(side: Side) {
        sideStore.side = side
        sideFlow.value = side
        if (side == Side.Computer) refresh() else { listJob?.cancel(); moreJob?.cancel(); listGeneration++ }
    }

    private fun initialList(): ComputerList = when {
        store.relayAccount() != null -> ComputerList.Loading
        store.list().isEmpty() -> ComputerList.NotPaired
        store.list().firstOrNull { it.id == store.openId }?.revoked == true -> ComputerList.Revoked
        else -> ComputerList.Loading
    }

    /**
     * 手动刷新:重新读会话列表,并让按钮转圈直到拿到一次结果。最多转 [MANUAL_REFRESH_TIMEOUT_MS],
     * 网络卡住时不会一直转;已经在刷新就不重复发起。
     */
    fun manualRefresh() {
        if (!refreshingFlow.compareAndSet(false, true)) return
        refreshTimeout?.cancel()
        refreshTimeout = scope.launch {
            delay(MANUAL_REFRESH_TIMEOUT_MS)
            refreshingFlow.value = false
        }
        forcePresenceRefresh = true
        refresh()
    }

    private fun refreshDone() {
        refreshingFlow.value = false
        refreshTimeout?.cancel()
    }

    /** 开始(或重新开始)读当前电脑的会话列表。切到电脑一侧、配对完成、网络回来时都调它。 */
    fun refresh() {
        listJob?.cancel()
        moreJob?.cancel()
        listGeneration++
        listCursor = null
        listAppended = false
        store.relayAccount()?.let { account ->
            listJob = scope.launch { relayLoop(account) }
            return
        }
        val id = store.openId
        if (id == null) {
            listFlow.value = ComputerList.NotPaired
            presenceFlow.value = ComputerLink.Offline
            refreshDone()
            return
        }
        listJob = scope.launch {
            while (ownsDirectList(id)) {
                try {
                    val boot = clientFor(id).decode(WireDesktopBootstrap.serializer(), "GET", "/v0/bootstrap/desktop")
                    if (!ownsDirectList(id)) return@launch
                    listFlow.value = ComputerList.Ready(ComputerHome.items(boot))
                    presenceFlow.value = ComputerLink.Online
                    refreshDone()
                    delay(LIST_REFRESH_MS)
                } catch (e: CancellationException) {
                    throw e
                } catch (e: AgentConnectionException) {
                    if (!ownsDirectList(id)) return@launch
                    if (e.reason == AgentConnectionException.Reason.Revoked) {
                        store.markRevoked(id)
                        listFlow.value = ComputerList.Revoked
                        presenceFlow.value = ComputerLink.Revoked
                        refreshDone()
                        return@launch
                    }
                    if (listFlow.value !is ComputerList.Ready) listFlow.value = ComputerList.Offline
                    refreshDone()
                    presenceFlow.value = ComputerLink.Offline
                    delay(maxOf(retryMillis, 30_000L))
                } catch (_: Exception) {
                    if (!ownsDirectList(id)) return@launch
                    if (listFlow.value !is ComputerList.Ready) listFlow.value = ComputerList.Offline
                    refreshDone()
                    presenceFlow.value = ComputerLink.Offline
                    delay(maxOf(retryMillis, 30_000L))
                }
            }
        }
    }

    private suspend fun ownsDirectList(id: String): Boolean {
        currentCoroutineContext().ensureActive()
        return store.relayAccount() == null && store.openId == id
    }

    private suspend fun ownsRelayList(account: RelayAccount): Boolean {
        currentCoroutineContext().ensureActive()
        return sameRelayIdentity(account)
    }

    /** 中继一侧的会话列表:连上服务器、列会话,之后每隔一会儿刷新(新会话、批准请求都会让它变)。 */
    private suspend fun relayLoop(initial: RelayAccount) {
        var account = initial
        while (ownsRelayList(account)) {
            // Resolve the current token every iteration; relayFor also checks the full snapshot.
            account = store.relayAccount() ?: return
            try {
                val client = relayFor(account)
                if (listFlow.value !is ComputerList.Ready) {
                    // 缓存里的 desktop 会话是中继通道(标题 "PoemAI · 电脑名"),不是电脑里的真实对话,不能当列表显示
                    val local = client.cachedSessions().filter { !it.desktop }
                    if (!ownsRelayList(account)) return
                    if (local.isNotEmpty()) listFlow.value = ComputerList.Ready(local.map { item ->
                        ComputerChatItem(item.id, item.title, isBot = false, working = false, needsYou = item.needsYou, updatedAt = item.updatedAt)
                    })
                }
                val force = forcePresenceRefresh
                forcePresenceRefresh = false
                // 手动检测:绕过退避、必要时重建长连接,再真正去服务器查一次在线状态
                if (force) client.probeNow()
                val relaySessions = client.sessions(force = force)
                if (!ownsRelayList(account)) return
                syncComputers(client)
                if (client.desktopLink.value != ComputerLink.Online) {
                    if (listFlow.value !is ComputerList.Ready) listFlow.value = ComputerList.Offline
                    refreshDone()
                    withTimeoutOrNull(10_000) { client.desktopLink.first { it == ComputerLink.Online || it == ComputerLink.Revoked } }
                    continue
                }
                listPageLock.withLock {
                    val page = client.desktopItems(query = listQuery, sort = listSort, active = listActive)
                    if (!ownsRelayList(account)) return
                    val items = page?.map { item ->
                        val mine = relaySessions.filter { it.desktop && (selectedFlow.value == null || it.computerKey == selectedFlow.value) }
                        val hostWaiting = mine.any { it.needsYou }
                        val ids = mine.flatMap { it.waitingSessionIds }.toSet()
                        when {
                            item.agentId in ids -> item.copy(needsYou = true, working = false)
                            ids.isEmpty() && hostWaiting && item.working -> item.copy(needsYou = true, working = false)
                            else -> item
                        }
                    } ?: relaySessions.filter { !it.desktop }.map {
                        ComputerChatItem(it.id, it.title, isBot = false, working = it.active && !it.needsYou, needsYou = it.needsYou, updatedAt = it.updatedAt)
                    }
                    val old = listFlow.value as? ComputerList.Ready
                    val merged = if (listAppended) (items + old?.items.orEmpty()).distinctBy { it.agentId } else items
                    if (!listAppended) listCursor = client.desktopNextCursor
                    listFlow.value = ComputerList.Ready(merged, if (listAppended) old?.hasMore == true else client.desktopHasMore)
                    notifier?.update(merged.filter { it.needsYou }.associate { it.agentId to it.title })
                }
                refreshDone()
                // 电脑上有提问/权限在等:发系统通知(只在新出现时响一次,处理掉后撤销)
                delay(LIST_REFRESH_MS)
            } catch (e: CancellationException) {
                throw e
            } catch (e: RelayException) {
                if (!ownsRelayList(account)) return
                if (store.relayAccount() != account) continue
                relayDiagnostic("relay list failed: status=${e.status} ${e.message}", e)
                if (e.status == 401 || e.status == 403 ||
                    (relayAccountSnapshot == account && relay?.connection?.rejected?.value == true)) {
                    tokenRejected()
                    refreshDone()
                    return
                }
                if (listFlow.value !is ComputerList.Ready) listFlow.value = ComputerList.Offline
                refreshDone()
                delay(maxOf(retryMillis, 30_000L))
            } catch (e: Exception) {
                if (!ownsRelayList(account)) return
                if (store.relayAccount() != account) continue
                relayDiagnostic("relay list failed", e)
                if (listFlow.value !is ComputerList.Ready) listFlow.value = ComputerList.Offline
                refreshDone()
                delay(maxOf(retryMillis, 30_000L))
            }
        }
    }

    /** Search/sort happens on desktop summaries; it never opens conversation bodies. */
    fun filterComputerList(query: String, sort: String, active: Boolean) {
        if (listQuery == query && listSort == sort && listActive == active) return
        listQuery = query; listSort = sort; listActive = active
        if (store.relayAccount() != null && presenceFlow.value == ComputerLink.Online) {
            listFlow.value = ComputerList.Loading
            refresh()
        }
    }

    fun loadMoreComputerChats() {
        if (presenceFlow.value != ComputerLink.Online) return
        if (moreJob?.isActive == true) return
        val account = store.relayAccount() ?: return
        val generation = listGeneration
        moreJob = scope.launch {
            listPageLock.withLock {
                val old = listFlow.value as? ComputerList.Ready ?: return@withLock
                val cursor = listCursor ?: return@withLock
                if (!old.hasMore || !ownsRelayList(account) || generation != listGeneration) return@withLock
                listFlow.value = old.copy(loadingMore = true, failure = null)
                try {
                    val client = relayFor(account)
                    val more = client.desktopItems(cursor, listQuery, listSort, listActive).orEmpty()
                    if (!ownsRelayList(account) || generation != listGeneration) return@withLock
                    if (client.desktopHasMore && (client.desktopNextCursor == null || client.desktopNextCursor == cursor))
                        throw RelayException("Invalid list cursor")
                    listCursor = client.desktopNextCursor
                    listAppended = true
                    listFlow.value = ComputerList.Ready((old.items + more).distinctBy { it.agentId }, client.desktopHasMore)
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) {
                    if (ownsRelayList(account) && generation == listGeneration)
                        listFlow.value = old.copy(failure = "加载失败，请重试")
                } finally {
                    if (generation == listGeneration) {
                        val current = listFlow.value as? ComputerList.Ready
                        if (current?.loadingMore == true) listFlow.value = current.copy(loadingMore = false)
                    }
                }
            }
        }
    }

    private fun relayFor(account: RelayAccount): RelayClient {
        relay?.takeIf { relayAccountSnapshot == account }?.let { return it }
        closeRelay()
        val connection = makeConnection(account, scope).also { it.start() }
        val client = RelayClient(account, relayHttp, connection, scope, cache = store.cache(account)).also {
            it.selectedComputer = selectedFlow.value
            it.modelMeta = ::modelMeta
            it.diag = { message -> relayDiagnostic(message, null) }
        }
        relay = client
        relayAccountSnapshot = account
        presenceWatch = scope.launch { client.desktopLink.collect { presenceFlow.value = it } }
        // 服务器在连接上直接说"令牌无效"(设备被移除、管理员踢下线、改了密码):立刻回到登录,不等下一次列表请求
        rejectedWatch?.cancel()
        rejectedWatch = scope.launch {
            connection.rejected.first { it }
            if (relay === client && store.relayAccount() == account) tokenRejected()
        }
        return client
    }

    private var rejectedWatch: Job? = null

    private fun closeRelay() {
        presenceWatch?.cancel(); presenceWatch = null
        presenceFlow.value = ComputerLink.Offline
        listCursor = null
        listAppended = false
        rejectedWatch?.cancel()
        rejectedWatch = null
        relay?.close()
        relay = null
        relayAccountSnapshot = null
        sessions.values.forEach { it.stop() }
        sessions.clear()
    }

    /** 这台手机在自建服务器上有没有账号(配对过电脑)。 */
    val hasRelay: Boolean get() = store.relayAccount() != null

    /** 上次用的服务器,配对页预填。 */
    var lastServer: String?
        // 保留用户明确保存的服务器地址，仅在未配置时使用 Happy 默认服务器。
        get() = store.relayServer?.takeIf { it.isNotBlank() } ?: DEFAULT_RELAY_SERVER
        set(value) { store.relayServer = value }

    /** 登录/注册请求带的设备信息;deviceId 首次生成后持久保存。 */
    fun deviceInfo(): DeviceInfo = DeviceInfo(
        DeviceIds.load(store.deviceIdStore), DeviceIds.deviceName(deviceName), "android",
        osName = "Android", osVersion = "${android.os.Build.VERSION.RELEASE} (API ${android.os.Build.VERSION.SDK_INT})",
        appVersion = jensen.poem.BuildConfig.VERSION_NAME,
        userAgent = "PoemAndroid/${jensen.poem.BuildConfig.VERSION_NAME} (Android ${android.os.Build.VERSION.RELEASE}; ${android.os.Build.MANUFACTURER} ${android.os.Build.MODEL})",
    )

    /** `GET /v1/login/captcha`:取一张新的图片验证码(SVG 源码)。 */
    suspend fun fetchCaptcha(server: String): Captcha = RelayLogin(relayHttp).captcha(server)

    /** `GET /v1/login/config`:服务器是否开放注册。 */
    suspend fun registrationEnabled(server: String): Boolean = RelayLogin(relayHttp).registrationEnabled(server)

    /**
     * 账号登录(或注册):拿到和扫码配对相同结构的 [RelayAccount] 存下来,不用再扫码,
     * 同账号下电脑建的会话直接出现在列表里。失败抛 [RelayException](message 可直接给人看,[RelayException.code] 给界面选文案)。
     * 登录需要两步验证时抛 `code == "2fa_required"`,[RelayException.challenge] 交给 [loginTwoFactor]。
     * 注册成功即已登录(服务器随即返回令牌)。
     */
    suspend fun loginRelay(server: String, username: String, password: String, register: Boolean, captcha: CaptchaAnswer? = null, email: String? = null, emailProof: jensen.poem.happy.link.EmailProof? = null): String = authenticate { login ->
        val device = deviceInfo()
        if (register) login.register(server, username, password, captcha, device, email, emailProof) else login.login(server, username, password, captcha, device)
    }

    /** 两步验证的第二步:用登录时拿到的 [challenge] 和验证器里的 6 位码完成登录。 */
    suspend fun loginTwoFactor(server: String, password: String, challenge: String, totpCode: String): String =
        authenticate { it.loginTwoFactor(server, password, challenge, totpCode) }

    private suspend fun authenticate(block: suspend (RelayLogin) -> RelayAccount): String {
        val context = currentCoroutineContext()
        context.ensureActive()
        val request = Any()
        val snapshot = synchronized(loginLock) {
            loginRequest = request
            store.captureRelayLogin()
        }
        val check: suspend () -> Unit = {
            context.ensureActive()
            synchronized(loginLock) {
                if (loginRequest !== request || !store.ownsRelayLogin(snapshot))
                    throw CancellationException("Login request superseded")
            }
        }
        val account = try {
            check()
            block(RelayLogin(relayHttp, beforeRequest = check))
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // Stale password errors and 2FA challenges must not alter the current page.
            check()
            throw e
        }
        // Publication failures belong to the current operation, not an obsolete response.
        return synchronized(loginLock) {
            context.ensureActive()
            if (loginRequest !== request || !store.saveRelayAccountIfCurrentLogin(snapshot, account))
                throw CancellationException("Login request superseded")
            adopt(account)
        }
    }

    // The current login was conditionally saved while holding loginLock.
    private fun adopt(account: RelayAccount): String {
        profileFlow.value = null
        store.relayServer = account.server
        closeRelay()
        invalidateModelSync(ModelSyncStatus.Idle)
        listFlow.value = ComputerList.Loading
        if (sideFlow.value == Side.Computer) refresh()
        return account.server
    }

    /** 当前登录的账号(没登录为 null);账号页用。 */
    val account: RelayAccount? get() = store.relayAccount()
    private val profileFlow = MutableStateFlow<jensen.poem.happy.link.AccountProfile?>(null)
    val profile: kotlinx.coroutines.flow.StateFlow<jensen.poem.happy.link.AccountProfile?> = profileFlow

    /**
     * 跑一个已登录的账号接口。令牌失效(401)时清本地账号、列表变成 Revoked,再把异常抛回去——
     * 界面据此回到登录页。已经过期的账号请求按取消处理,不会把旧资料或登出错误交给当前页面。
     */
    suspend fun <T> accountCall(block: suspend (AccountApi) -> T): T {
        val snapshot = store.captureRelayAccount() ?: throw RelayException("Not signed in", 401)
        return accountCall(snapshot, block)
    }

    private suspend fun <T> accountCall(snapshot: ComputerStore.RelaySnapshot, block: suspend (AccountApi) -> T): T {
        try {
            ensureAccountRequestActive(snapshot)
            val cache = store.cache(snapshot.account)
            val cachedHttp = cache?.let { jensen.poem.happy.link.CachedRelayHttp(relayHttp, it) } ?: relayHttp
            val api = AccountApi(cachedHttp, snapshot.account, beforeRequest = { ensureAccountRequestActive(snapshot) })
            if (profileFlow.value == null && cache != null) {
                val saved = try { cache.read("profile") } catch (e: CancellationException) { throw e } catch (_: Exception) { null }
                ensureAccountRequestActive(snapshot)
                if (saved != null) profileFlow.value = api.profile(saved)
            }
            val result = block(api)
            ensureAccountRequestActive(snapshot)
            if (result is jensen.poem.happy.link.AccountProfile) profileFlow.value = result
            return result
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            currentCoroutineContext().ensureActive()
            // The page also interprets 401 as logout; stale errors must not reach it.
            if (!store.ownsRelayAccount(snapshot)) throw CancellationException("Account request superseded", e)
            if (e is RelayException && e.isTokenRejected) {
                if (!store.clearRelayAccountIfCurrent(snapshot)) throw CancellationException("Account credentials superseded", e)
                relayRejected()
            }
            throw e
        }
    }

    private suspend fun ensureAccountRequestActive(snapshot: ComputerStore.RelaySnapshot) {
        currentCoroutineContext().ensureActive()
        if (!store.ownsRelayAccount(snapshot)) throw CancellationException("Account request superseded")
    }

    // Token renewal keeps the account identity. A different server or master key does not.
    private fun sameRelayIdentity(account: RelayAccount): Boolean = store.relayAccount()?.let {
        it.server == account.server && it.secret == account.secret
    } == true

    private fun invalidateModelSync(status: ModelSyncStatus) = synchronized(modelSyncLock) {
        modelSyncRequest = null
        modelsStore.setStatus(status)
    }

    // Call while holding modelSyncLock so ownership checks and model updates stay together.
    private fun isLatestModelSync(request: Any, snapshot: ComputerStore.RelaySnapshot): Boolean =
        modelSyncRequest === request && store.ownsRelayAccount(snapshot)

    // ---------- "电脑"对话的模型设置(协议见 MODEL_SYNC_PROTOCOL.md) ----------

    /** "电脑"对话的模型设置和上次同步的状态。 */
    fun computerModels(): StateFlow<ComputerModelsState> = modelsStore.state

    /** 本账号的选择键:服务器加主密钥的哈希前缀(不存密钥本身)。 */
    fun modelAccountKey(): String? = store.relayAccount()?.let {
        val h = java.security.MessageDigest.getInstance("SHA-256").digest(it.secret.toByteArray())
        it.server + "#" + h.take(6).joinToString("") { b -> "%02x".format(b) }
    }

    /** 手机在"电脑"对话里选的供应商/模型;没选为 null(电脑用它当前激活的配置)。 */
    fun computerPick(): jensen.poem.happy.link.ComputerModelPick? = modelsStore.state.value.selectionFor(modelAccountKey())

    fun selectComputerModel(pick: jensen.poem.happy.link.ComputerModelPick?) { modelAccountKey()?.let { modelsStore.select(it, pick) } }

    fun saveComputerProfile(profile: jensen.poem.happy.link.SyncProfile) = modelsStore.saveProfile(profile)
    fun removeComputerProfile(id: String) = modelsStore.removeProfile(id)

    /** 把最近一次同步来的电脑供应商导入"电脑模式"这份设置(覆盖同 id 的,手机上自己加的留着)。 */
    fun importComputerModels(): Int = modelsStore.importFromSynced()

    /** 每条消息的 `meta.model`;没选就不带。 */
    private fun modelMeta(): kotlinx.serialization.json.JsonObject? {
        val state = modelsStore.state.value
        val pick = state.selectionFor(modelAccountKey()) ?: return null
        val profile = state.profiles.firstOrNull { it.id == pick.profileId } ?: return null
        val synced = state.synced?.profiles?.firstOrNull { it.id == profile.id }
        jensen.poem.happy.link.ModelSync.metaModelKeyProblem(profile)?.let { android.util.Log.w("PoemRelay", it) }
        return jensen.poem.happy.link.ModelSync.metaModel(profile, pick.model, synced, pick.reasoningEffort)
    }

    /**
     * 从电脑拉模型设置(进设置的模型页、进"电脑"对话时调)。失败不抛:结果记在 [computerModels] 的 status 里
     * (未同步/失败/密钥不匹配)。令牌失效按账号接口一样处理。
     * [importProfiles] 只在本次有效响应成功时导入,不会在失败后套用旧缓存。
     */
    suspend fun syncComputerModels(importProfiles: Boolean = false) {
        val context = currentCoroutineContext()
        context.ensureActive()
        val request = Any()
        val snapshot = synchronized(modelSyncLock) {
            modelSyncRequest = request
            store.captureRelayAccount().also {
                modelsStore.setStatus(if (it == null) ModelSyncStatus.NoAccount else ModelSyncStatus.Syncing)
            }
        } ?: return
        try {
            // Only models are pulled here; the account master secret is never uploaded.
            // Transports may complete after cancellation, including with a non-cancellation error.
            // Recheck before interpreting either outcome or publishing it to the model store.
            val outcome = runCatching { jensen.poem.happy.link.ModelSync.fetch(relayHttp, snapshot.account) }
            context.ensureActive()
            val r = outcome.getOrThrow()
            synchronized(modelSyncLock) {
                context.ensureActive()
                if (!isLatestModelSync(request, snapshot)) return
                when (r) {
                    is jensen.poem.happy.link.ModelSyncResult.Synced -> modelsStore.onSynced(r.payload, clock(), importProfiles)
                    jensen.poem.happy.link.ModelSyncResult.NotSynced -> modelsStore.setStatus(ModelSyncStatus.NotSynced)
                    jensen.poem.happy.link.ModelSyncResult.KeyMismatch -> modelsStore.setStatus(ModelSyncStatus.KeyMismatch)
                }
            }
        } catch (e: CancellationException) {
            synchronized(modelSyncLock) {
                if (isLatestModelSync(request, snapshot)) modelsStore.setStatus(ModelSyncStatus.Idle)
            }
            throw e
        } catch (e: RelayException) {
            synchronized(modelSyncLock) {
                if (isLatestModelSync(request, snapshot)) {
                    if (e.isTokenRejected && store.clearRelayAccountIfCurrent(snapshot)) relayRejected()
                    else modelsStore.setStatus(ModelSyncStatus.Failed)
                }
            }
        } catch (_: Exception) {
            synchronized(modelSyncLock) {
                if (isLatestModelSync(request, snapshot)) modelsStore.setStatus(ModelSyncStatus.Failed)
            }
        }
    }

    /** 服务器不再认这个令牌:忘掉账号,回到需要登录的状态。 */
    fun tokenRejected() {
        store.clearRelayAccount()
        relayRejected()
    }

    private fun relayRejected() {
        profileFlow.value = null
        invalidateModelSync(ModelSyncStatus.NoAccount)
        closeRelay()
        listJob?.cancel()
        listFlow.value = ComputerList.Revoked
    }

    /** 改密码;成功后换上服务器给的新令牌(其他设备已被下线),并用新令牌重连。 */
    suspend fun changePassword(username: String, oldPassword: String, newPassword: String, proof: jensen.poem.happy.link.EmailProof? = null) {
        val snapshot = store.captureRelayAccount() ?: throw RelayException("Not signed in", 401)
        val updated = accountCall(snapshot) { it.changePassword(username, oldPassword, newPassword, proof) }
        currentCoroutineContext().ensureActive()
        if (!store.completeRelayPasswordChange(snapshot, updated.token)) throw CancellationException("Password request superseded")
        closeRelay()
        listFlow.value = ComputerList.Loading
        if (sideFlow.value == Side.Computer) refresh()
    }

    /** 退出登录:先清本地账号,再 best-effort 通知服务器;取消请求也不会保留账号或清掉后来登录的账号。 */
    suspend fun requestEmailCode(server: String, email: String, purpose: String): jensen.poem.happy.link.EmailChallenge = RelayLogin(relayHttp).requestEmailCode(server, email, purpose)

    suspend fun resetPasswordByEmail(server: String, email: String, password: String, proof: jensen.poem.happy.link.EmailProof) =
        RelayLogin(relayHttp).resetPassword(server, email, password, proof)

    suspend fun bindEmail(email: String, proof: jensen.poem.happy.link.EmailProof, oldProof: jensen.poem.happy.link.EmailProof? = null): jensen.poem.happy.link.AccountProfile {
        val snapshot = store.captureRelayAccount() ?: throw RelayException("Not signed in", 401)
        val (profile, updated) = accountCall(snapshot) { it.bindEmail(email, proof, oldProof) }
        currentCoroutineContext().ensureActive()
        if (!store.completeRelayPasswordChange(snapshot, updated.token)) throw CancellationException("Email request superseded")
        profileFlow.value = profile
        closeRelay()
        if (sideFlow.value == Side.Computer) refresh()
        return profile
    }

    suspend fun signOut() {
        val account = store.relayAccount()
        forgetRelay()
        account?.let { AccountApi(relayHttp, it).logout() }
    }

    /** 忘掉中继账号和它的所有会话(电脑端要重新配对)。 */
    fun forgetRelay() {
        profileFlow.value = null
        store.clearRelayAccount()
        closeRelay()
        invalidateModelSync(ModelSyncStatus.NoAccount)
        listJob?.cancel()
        listFlow.value = if (store.list().isEmpty()) ComputerList.NotPaired else ComputerList.Loading
        if (store.list().isNotEmpty() && sideFlow.value == Side.Computer) refresh()
    }

    /** 配对完成:存下凭据、把这台设为打开的,并开始读它的会话。 */
    fun paired(name: String, credentials: AgentConnectionCredentials): Computer {
        val computer = store.add(name, credentials, id = "computer-${UUID.randomUUID()}")
        closeTransport()
        sessions.values.forEach { it.stop() }
        sessions.clear()
        listFlow.value = ComputerList.Loading
        if (sideFlow.value == Side.Computer) refresh()
        return computer
    }

    /**
     * 电脑上的会话管理。电脑 GUI 的会话 id 和中继上的"手机视图"会话是两套,
     * 所以列表里的每一项带的是电脑 GUI 会话 id,这里直接转给电脑去办。
     */
    suspend fun renameComputerChat(id: String, title: String) { requireRelay().renameSession(id, title); refresh() }
    suspend fun deleteComputerChat(id: String) { requireRelay().deleteSession(id); refresh() }
    fun recentDirs(): List<String> = store.recentDirs()

    suspend fun newComputerChat(workingDirectory: String? = null): String? {
        val made = requireRelay().createSession(workingDirectory = workingDirectory)
        workingDirectory?.takeIf { it.isNotBlank() }?.let { store.rememberDir(it) }
        refresh()
        return (made["session"] as? kotlinx.serialization.json.JsonObject)?.get("id")?.let { (it as? kotlinx.serialization.json.JsonPrimitive)?.content }
    }

    /** Separate transport ownership: closing a screen must never stop WeChat's subscription. */
    private suspend fun wechatClient(): Pair<RelayAccount, RelayClient> {
        val account = store.relayAccount() ?: error("请先登录 Poem 并连接电脑")
        // Reuse the account-wide cooldown before opening a separately owned subscription.
        relayFor(account).requireDesktopOnline()
        val connection = makeConnection(account, scope).also { it.start() }
        val client = RelayClient(account, relayHttp, connection, scope).also { it.selectedComputer = selectedFlow.value; it.modelMeta = ::modelMeta }
        try {
            client.sessions()
            check(store.relayAccount() == account) { "Poem 账号已变更，请重新选择会话" }
            return account to client
        } catch (e: Exception) { client.close(); throw e }
    }

    suspend fun wechatChats(
        cursor: String? = null,
        query: String = "",
        sort: String = "recent",
    ): Pair<List<ComputerChatItem>, String?> {
        val (account, client) = wechatClient()
        try {
            val items = client.desktopItems(cursor, query = query, sort = sort) ?: error("电脑未在线，请启动电脑端 Poem")
            check(store.relayAccount() == account) { "Poem 账号已变更" }
            return items to client.desktopNextCursor.takeIf { client.desktopHasMore }
        } finally { client.close() }
    }

    suspend fun openWechatChat(id: String): WechatComputerConnection {
        val (account, client) = wechatClient()
        try {
            val snapshot = client.desktopHistory(id)
            check(snapshot.verifiedOnline) { "电脑离线，请稍后重试" }
            val chat = client.chat(id)
            chat.start()
            return WechatComputerConnection(client, chat, snapshot) { store.relayAccount() == account }
        } catch (e: Exception) { client.close(); throw e }
    }
    suspend fun forkComputerChat(id: String, messageId: String? = null): String {
        val reply = requireRelay().forkSession(id, messageId)
        val newId = ((reply["session"] as? JsonObject)?.get("id") as? JsonPrimitive)?.content
            ?.takeIf { it.isNotBlank() } ?: error("Computer returned no branch session ID")
        refresh()
        return newId
    }
    suspend fun rollbackComputerChat(id: String, messageId: String) { requireRelay().rollbackSession(id, messageId) }

    /** 调电脑上的方法(电脑设置、MCP、插件、权限、工作目录)。电脑没开 PoemAI 或没登录会抛 [RelayException]。 */
    suspend fun callComputer(method: String, params: kotlinx.serialization.json.JsonObject = kotlinx.serialization.json.buildJsonObject {}): kotlinx.serialization.json.JsonObject =
        requireRelay().desktop(method, params)

    suspend fun ensureComputerOnline() { requireRelay().requireDesktopOnline() }

    /** Start observation from remote settings even when the computer drawer has not been opened. */
    fun checkPresence() {
        if (!hasRelay) return
        val client = requireRelay()
        scope.launch {
            try { client.sessions() }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { /* State is published by RelayClient; account actions remain usable. */ }
        }
    }

    private fun requireRelay(): RelayClient {
        val account = store.relayAccount() ?: run {
            closeRelay()
            throw RelayException("Not connected to a computer")
        }
        return relayFor(account)
    }

    /** 某个会话的运行体;打开了才建,同一个会话拿到同一个。 */
    fun session(agentId: String): ComputerChat {
        store.relayAccount()?.let { return relayFor(it).chat(agentId) }
        if (relay != null) closeRelay()
        val id = store.openId ?: error("no open computer")
        return sessions.getOrPut("$id/$agentId") {
            val agent = clientFor(id)
            ComputerChatSession(agentId, ConversationApi { method, path, body, category -> agent.send(method, path, body, category = category) }, agent::events, scope)
        }
    }

    /** 解除配对:忘掉这台电脑(凭据也删),回到"没配对"或下一台。 */
    fun unpair(id: String) {
        store.remove(id)
        if (client?.first == id) closeTransport()
        sessions.entries.removeAll { (key, session) -> key.startsWith("$id/").also { if (it) session.stop() } }
        if (store.list().isEmpty()) {
            listJob?.cancel()
            listFlow.value = ComputerList.NotPaired
        } else if (sideFlow.value == Side.Computer) refresh()
    }

    private fun clientFor(id: String): AgentClient {
        client?.takeIf { it.first == id }?.let { return it.second }
        val credentials = store.credentials(id) ?: run {
            // 密钥库里的钥匙没了(换机恢复):当作要重新配对
            store.markRevoked(id)
            throw AgentConnectionException(AgentConnectionException.Reason.Revoked)
        }
        closeTransport()
        val transport = makeTransport(credentials).also { this.transport = id to it }
        return AgentClient(transport, credentials.deviceToken).also { client = id to it }
    }

    private fun closeTransport() {
        val old = transport?.second
        transport = null
        client = null
        if (old != null) scope.launch { runCatching { old.close() } }
    }

    private companion object {
        const val LIST_REFRESH_MS = 20_000L
        const val MANUAL_REFRESH_TIMEOUT_MS = 10_000L
    }
}

class WechatComputerConnection(
    val client: RelayClient,
    val chat: ComputerChat,
    val initial: jensen.poem.happy.link.DesktopHistorySnapshot,
    val ownsAccount: () -> Boolean,
) : AutoCloseable {
    override fun close() { chat.stop(); client.close() }
}

/** 选的是手机还是电脑,记在本机,下次打开还是上次那一侧。 */
class SideStore(private val prefs: android.content.SharedPreferences) {
    var side: Side
        get() = if (prefs.getString(KEY, null) == Side.Computer.name) Side.Computer else Side.Phone
        set(value) { prefs.edit().putString(KEY, value.name).apply() }

    private companion object { const val KEY = "side" }
}

/** 默认中继服务器;配对页和账号登录页预填它。 */
const val DEFAULT_RELAY_SERVER = "https://www.poemai.top:27197"
