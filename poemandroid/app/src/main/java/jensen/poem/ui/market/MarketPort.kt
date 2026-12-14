package jensen.poem.ui.market

import jensen.poem.plugin.PluginRecord
import jensen.poem.plugin.market.MarketInstallStage
import jensen.poem.plugin.market.MarketComment
import jensen.poem.plugin.market.MarketPluginDetail
import jensen.poem.plugin.market.MarketPluginPage
import jensen.poem.plugin.market.MarketQuery
import jensen.poem.plugin.market.MarketRating
import jensen.poem.plugin.market.MarketRepository
import jensen.poem.plugin.market.RevocationState
import jensen.poem.plugin.market.UpdateInfo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** 界面只依赖这个接口(测试里用假实现);生产实现 [RepositoryMarketPort] 委托给 [MarketRepository]。 */
interface MarketPort {
    suspend fun search(query: MarketQuery): Result<MarketPluginPage>
    suspend fun detail(id: String): Result<MarketPluginDetail>
    suspend fun install(id: String, version: String?, onStage: (MarketInstallStage) -> Unit = {}): Result<PluginRecord>
    suspend fun checkUpdates(installed: List<PluginRecord>): List<UpdateInfo>
    suspend fun refreshRevocations(): Result<RevocationState>

    suspend fun comments(id: String): Result<List<MarketComment>>
    suspend fun ratings(id: String): Result<List<MarketRating>>
    suspend fun rate(id: String, rating: Int, review: String?, version: String?): Result<Unit>
    suspend fun comment(id: String, content: String, parentId: String? = null): Result<Unit>
    suspend fun like(commentId: String): Result<Unit>
    suspend fun report(commentId: String, reason: String?): Result<Unit>

    /** 已登录且账号服务器与市场同源时才能写；否则界面显示“请先登录”。 */
    fun canWrite(): Boolean
}

/** 安装和检查更新放到 IO 线程(核心里的网络请求本身已切到 IO)。 */
class RepositoryMarketPort(private val repo: MarketRepository) : MarketPort {
    override suspend fun search(query: MarketQuery): Result<MarketPluginPage> = repo.search(query)

    override suspend fun detail(id: String): Result<MarketPluginDetail> = repo.detail(id)

    override suspend fun install(id: String, version: String?, onStage: (MarketInstallStage) -> Unit): Result<PluginRecord> =
        withContext(Dispatchers.IO) { repo.install(id, version, onStage) }

    override suspend fun checkUpdates(installed: List<PluginRecord>): List<UpdateInfo> =
        withContext(Dispatchers.IO) { repo.checkUpdates(installed) }

    override suspend fun refreshRevocations(): Result<RevocationState> =
        withContext(Dispatchers.IO) { repo.refreshRevocations() }

    override suspend fun comments(id: String) = repo.comments(id)
    override suspend fun ratings(id: String) = repo.ratings(id)
    override suspend fun rate(id: String, rating: Int, review: String?, version: String?) = repo.rate(id, rating, review, version)
    override suspend fun comment(id: String, content: String, parentId: String?) = repo.comment(id, content, parentId)
    override suspend fun like(commentId: String) = repo.like(commentId)
    override suspend fun report(commentId: String, reason: String?) = repo.report(commentId, reason)
    override fun canWrite(): Boolean = repo.canWrite()
}
