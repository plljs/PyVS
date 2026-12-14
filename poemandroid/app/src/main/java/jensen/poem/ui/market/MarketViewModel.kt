package jensen.poem.ui.market

import jensen.poem.plugin.PluginRecord
import jensen.poem.plugin.SemVer
import jensen.poem.plugin.market.MarketInstallStage
import jensen.poem.plugin.market.MarketPluginSummary
import jensen.poem.plugin.market.MarketQuery
import jensen.poem.plugin.market.UpdateInfo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** 列表的分类筛选,和服务端 `type` 一致。`null` 表示全部。 */
val MARKET_TYPES: List<String> = listOf("mcp", "skill", "software", "theme", "language", "workflow", "agent", "output-style", "bundle")

/** Android 目前只能安装的类型。 */
const val INSTALLABLE_TYPE = "skill"

/** 排序,值与服务端 `sort` 一致;默认不传(服务端按精选、下载量排)。 */
enum class MarketSort(val wire: String?) { Default(null), Downloads("downloads"), Rating("rating"), Updated("updated") }

data class MarketListState(
    val query: String = "",
    val type: String? = null,
    val sort: MarketSort = MarketSort.Default,
    val items: List<MarketPluginSummary> = emptyList(),
    val page: Int = 0,
    val totalPages: Int = 1,
    val loading: Boolean = false,
    val loadingMore: Boolean = false,
    val refreshing: Boolean = false,
    val failure: MarketFailure? = null,
    val updates: List<UpdateInfo> = emptyList(),
) {
    val hasMore: Boolean get() = page < totalPages
}

/** 安装的阶段,界面按它显示进度文字。 */
enum class InstallStage { FetchInfo, Download, Verify, Install, Done }

sealed interface InstallState {
    object Idle : InstallState
    data class Running(val id: String, val stage: InstallStage) : InstallState
    data class Failed(val id: String, val failure: MarketFailure) : InstallState
    data class Done(val id: String, val version: String) : InstallState
}

/**
 * 市场列表与安装的状态机。依赖 [MarketPort],不直接碰 Android。
 * 所有异步动作都挂在 [scope] 上;旋转不会重建它(MainActivity 的 configChanges 已包含 orientation/screenSize)。
 */
class MarketViewModel(
    val port: MarketPort,
    private val texts: MarketErrorCopy.Texts,
    private val scope: CoroutineScope,
    /** 用来取已装插件;安装成功后由界面侧的注册表更新。 */
    private val installed: () -> List<PluginRecord>,
    /** 安装成功后登记进注册表(PluginsScreen 里的 registry.install)。 */
    private val onInstalled: (PluginRecord) -> Unit,
    private val pageSize: Int = 20,
    private val debounceMs: Long = 350,
    /** 登记注册表等磁盘操作的线程;生产用 IO,测试换成测试调度器。 */
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val _list = MutableStateFlow(MarketListState())
    val list: StateFlow<MarketListState> = _list.asStateFlow()

    private val _install = MutableStateFlow<InstallState>(InstallState.Idle)
    val install: StateFlow<InstallState> = _install.asStateFlow()

    private var searchJob: Job? = null
    private var loadJob: Job? = null
    private var installJob: Job? = null
    private var batchJob: Job? = null

    /** 进入市场页时调用:后台刷新吊销列表(失败静默),然后检查更新。 */
    fun onEnter() {
        scope.launch {
            port.refreshRevocations()
            refreshUpdates()
        }
        reload(refreshing = false)
    }

    fun setQuery(text: String) {
        _list.update { it.copy(query = text) }
        searchJob?.cancel()
        searchJob = scope.launch {
            delay(debounceMs)
            reload(refreshing = false)
        }
    }

    fun setType(type: String?) {
        _list.update { it.copy(type = type) }
        reload(refreshing = false)
    }

    fun setSort(sort: MarketSort) {
        _list.update { it.copy(sort = sort) }
        reload(refreshing = false)
    }

    /** 下拉刷新:重新取第一页。 */
    fun refresh() = reload(refreshing = true)

    fun loadMore() {
        val s = _list.value
        if (s.loading || s.loadingMore || !s.hasMore) return
        loadJob?.cancel()
        _list.update { it.copy(loadingMore = true) }
        loadJob = scope.launch {
            val result = port.search(queryFor(s, s.page + 1))
            result.onSuccess { page ->
                _list.update {
                    it.copy(
                        items = it.items + page.items.filter { p -> it.items.none { old -> old.id == p.id } },
                        page = page.pagination.page,
                        totalPages = page.pagination.totalPages,
                        loadingMore = false,
                    )
                }
            }.onFailure { e ->
                _list.update { it.copy(loadingMore = false, failure = MarketErrorCopy.from(e, texts)) }
            }
        }
    }

    private fun reload(refreshing: Boolean) {
        loadJob?.cancel()
        val s = _list.value
        _list.update { it.copy(loading = !refreshing, refreshing = refreshing, loadingMore = false, failure = null) }
        loadJob = scope.launch {
            val result = port.search(queryFor(s, 1))
            result.onSuccess { page ->
                _list.update {
                    it.copy(
                        items = page.items,
                        page = page.pagination.page,
                        totalPages = page.pagination.totalPages,
                        loading = false,
                        refreshing = false,
                        failure = null,
                    )
                }
            }.onFailure { e ->
                _list.update { it.copy(loading = false, refreshing = false, items = emptyList(), failure = MarketErrorCopy.from(e, texts)) }
            }
        }
    }

    private fun queryFor(s: MarketListState, page: Int): MarketQuery = MarketQuery(
        query = s.query.trim().takeIf { it.isNotEmpty() },
        type = s.type,
        sort = s.sort.wire,
        page = page,
        pageSize = pageSize,
    )

    /** 检查已装插件的更新;失败静默(保留旧结果)。 */
    suspend fun refreshUpdates() {
        val records = installed()
        val result = runCatching { port.checkUpdates(records) }
        result.onSuccess { updates -> _list.update { it.copy(updates = updates) } }
    }

    /**
     * 安装一个插件。只允许 [INSTALLABLE_TYPE]:调用方应先用 [isInstallable] 挡住;这里再挡一次。
     * 成功后登记并刷新更新列表。取消(协程取消)时不记为失败,核心会清理临时包。
     */
    fun installPlugin(summary: MarketPluginSummary, version: String? = null) {
        if (!isInstallable(summary.type)) {
            _install.value = InstallState.Failed(summary.id, MarketFailure(MarketFailure.Kind.INCOMPATIBLE, texts.text(MarketFailure.Kind.INCOMPATIBLE)))
            return
        }
        installJob?.cancel()
        installJob = scope.launch { runInstall(summary.id, version) }
    }

    /** 同步版本的安装,供"全部更新"串行调用;不会取消外层。 */
    private suspend fun runInstall(id: String, version: String?): Result<PluginRecord> {
        _install.value = InstallState.Running(id, InstallStage.FetchInfo)
        val result = try {
            port.install(id, version) { stage ->
                // 取消后迟到的回调不能把状态改回"进行中"
                if ((_install.value as? InstallState.Running)?.id == id) _install.value = InstallState.Running(
                    id,
                    when (stage) {
                        MarketInstallStage.Fetch -> InstallStage.FetchInfo
                        MarketInstallStage.Download -> InstallStage.Download
                        MarketInstallStage.Verify -> InstallStage.Verify
                        MarketInstallStage.Install -> InstallStage.Install
                    },
                )
            }
        } catch (e: CancellationException) {
            _install.value = InstallState.Idle
            throw e
        }
        result.onSuccess { record ->
            // 登记写注册表文件,是磁盘操作,放到 IO
            withContext(io) { onInstalled(record) }
            _install.value = InstallState.Done(id, record.version)
            refreshUpdates()
        }.onFailure { e ->
            _install.value = InstallState.Failed(id, MarketErrorCopy.from(e, texts))
        }
        return result
    }

    fun cancelInstall() {
        installJob?.cancel()
        installJob = null
        _install.value = InstallState.Idle
    }

    /** 待更新里的破坏性更新(主版本变了)。必须逐个确认,不能被"全部更新"带过。 */
    fun breakingUpdates(): List<UpdateInfo> = _list.value.updates.filter { it.breaking }

    /**
     * 全部更新:只安装非破坏性的更新,逐个安装,失败继续其余,最后汇总。
     * 破坏性更新不在这里安装,由界面逐个确认后用 [installPlugin] 单独装。
     */
    fun updateAll(onSummary: (BatchResult) -> Unit) {
        val pending = _list.value.updates.filter { !it.breaking }
        val skipped = breakingUpdates().map { it.id }
        batchJob?.cancel()
        batchJob = scope.launch {
            val ok = mutableListOf<String>()
            val failed = mutableListOf<Pair<String, MarketFailure>>()
            for (u in pending) {
                val r = runInstall(u.id, u.latestVersion)
                r.onSuccess { ok += u.id }.onFailure { failed += u.id to MarketErrorCopy.from(it, texts) }
            }
            onSummary(BatchResult(ok, failed, skipped))
        }
    }

    data class BatchResult(val succeeded: List<String>, val failed: List<Pair<String, MarketFailure>>, val skippedBreaking: List<String>)

    companion object {
        fun isInstallable(type: String): Boolean = type == INSTALLABLE_TYPE

        /** 本地版本是否落后于市场最新版(两边都必须是合法 semver)。 */
        fun hasUpdate(installedVersion: String, latest: String): Boolean =
            SemVer.isValid(installedVersion) && SemVer.isValid(latest) && SemVer.compare(latest, installedVersion) > 0
    }
}
