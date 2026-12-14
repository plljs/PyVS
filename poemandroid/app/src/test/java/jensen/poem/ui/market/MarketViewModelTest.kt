package jensen.poem.ui.market

import jensen.poem.plugin.PluginRecord
import jensen.poem.plugin.market.MarketErrors
import jensen.poem.plugin.market.MarketException
import jensen.poem.plugin.market.MarketPagination
import jensen.poem.plugin.market.MarketPluginDetail
import jensen.poem.plugin.market.MarketPluginPage
import jensen.poem.plugin.market.MarketPluginSummary
import jensen.poem.plugin.market.MarketQuery
import jensen.poem.plugin.market.RevocationState
import jensen.poem.plugin.market.UpdateInfo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class MarketViewModelTest {
    /** 假端口:按脚本返回结果,记录调用。 */
    private class FakePort : MarketPort {
        var searchResult: Result<MarketPluginPage> = Result.success(MarketPluginPage())
        val searches = mutableListOf<MarketQuery>()
        var installResult: (String, String?) -> Result<PluginRecord> = { id, v -> Result.success(PluginRecord(id, id, v ?: "1.0.0")) }
        val installs = mutableListOf<Pair<String, String?>>()
        var updates: List<UpdateInfo> = emptyList()
        var revocationsRefreshed = 0
        var revocationResult: Result<RevocationState> = Result.success(RevocationState())

        override suspend fun search(query: MarketQuery): Result<MarketPluginPage> {
            searches += query
            return searchResult
        }
        override suspend fun detail(id: String): Result<MarketPluginDetail> = Result.failure(MarketException(MarketErrors.NETWORK, "n"))
        var stagesToEmit: List<jensen.poem.plugin.market.MarketInstallStage> = emptyList()
        val seenStates = mutableListOf<InstallState>()
        var stateProbe: (() -> InstallState)? = null
        override suspend fun install(id: String, version: String?, onStage: (jensen.poem.plugin.market.MarketInstallStage) -> Unit): Result<PluginRecord> {
            stagesToEmit.forEach { onStage(it); stateProbe?.let { p -> seenStates += p() } }
            installs += id to version
            return installResult(id, version)
        }
        override suspend fun checkUpdates(installed: List<PluginRecord>): List<UpdateInfo> = updates
        override suspend fun refreshRevocations(): Result<RevocationState> {
            revocationsRefreshed++
            return revocationResult
        }
        override suspend fun comments(id: String) = Result.success(emptyList<jensen.poem.plugin.market.MarketComment>())
        override suspend fun ratings(id: String) = Result.success(emptyList<jensen.poem.plugin.market.MarketRating>())
        override suspend fun rate(id: String, rating: Int, review: String?, version: String?) = Result.success(Unit)
        override suspend fun comment(id: String, content: String, parentId: String?) = Result.success(Unit)
        override suspend fun like(commentId: String) = Result.success(Unit)
        override suspend fun report(commentId: String, reason: String?) = Result.success(Unit)
        override fun canWrite() = false
    }

    private fun summary(id: String, type: String = "skill") = MarketPluginSummary(id = id, type = type, name = id)

    private fun vm(
        port: FakePort,
        scope: kotlinx.coroutines.test.TestScope,
        installed: List<PluginRecord> = emptyList(),
        recorded: MutableList<PluginRecord> = mutableListOf(),
    ) = MarketViewModel(
        port = port,
        texts = MarketErrorCopy.Texts { it.name },
        scope = scope,
        installed = { installed },
        onInstalled = { recorded += it },
        debounceMs = 0,
        // 与测试调度器共用同一个虚拟时钟,advanceUntilIdle 才能等到后台的登记完成
        io = kotlinx.coroutines.test.StandardTestDispatcher(scope.testScheduler),
    )

    @Test
    fun onEnterRefreshesRevocationsAndLoadsFirstPage() = runTest(StandardTestDispatcher()) {
        val port = FakePort()
        port.searchResult = Result.success(MarketPluginPage(listOf(summary("a.b")), MarketPagination(1, 20, 1, 1)))
        val vm = vm(port, this)
        vm.onEnter()
        advanceUntilIdle()
        assertEquals(1, port.revocationsRefreshed)
        assertEquals(1, vm.list.value.items.size)
        assertFalse(vm.list.value.loading)
    }

    @Test
    fun revocationFailureIsSilent() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply { revocationResult = Result.failure(MarketException(MarketErrors.NETWORK, "down")) }
        val vm = vm(port, this)
        vm.onEnter()
        advanceUntilIdle()
        assertEquals(null, vm.list.value.failure)
    }

    @Test
    fun searchErrorIsMappedToAFailure() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply { searchResult = Result.failure(MarketException("rate_limited", "slow down")) }
        val vm = vm(port, this)
        vm.onEnter()
        advanceUntilIdle()
        assertEquals(MarketFailure.Kind.RATE_LIMITED, vm.list.value.failure?.kind)
        assertEquals("RATE_LIMITED", vm.list.value.failure?.text)
    }

    @Test
    fun typeFilterAndSortAreSentToTheServer() = runTest(StandardTestDispatcher()) {
        val port = FakePort()
        val vm = vm(port, this)
        vm.setType("skill")
        advanceUntilIdle()
        vm.setSort(MarketSort.Downloads)
        advanceUntilIdle()
        assertEquals("skill", port.searches.last().type)
        assertEquals("downloads", port.searches.last().sort)
    }

    @Test
    fun defaultSortSendsNoSortParameter() = runTest(StandardTestDispatcher()) {
        val port = FakePort()
        val vm = vm(port, this)
        vm.onEnter()
        advanceUntilIdle()
        assertEquals(null, port.searches.last().sort)
    }

    @Test
    fun loadMoreAppendsAndSkipsDuplicates() = runTest(StandardTestDispatcher()) {
        val port = FakePort()
        port.searchResult = Result.success(MarketPluginPage(listOf(summary("a.b")), MarketPagination(1, 20, 40, 2)))
        val vm = vm(port, this)
        vm.onEnter()
        advanceUntilIdle()
        port.searchResult = Result.success(MarketPluginPage(listOf(summary("a.b"), summary("c.d")), MarketPagination(2, 20, 40, 2)))
        vm.loadMore()
        advanceUntilIdle()
        assertEquals(listOf("a.b", "c.d"), vm.list.value.items.map { it.id })
        assertFalse(vm.list.value.hasMore)
    }

    @Test
    fun installRecordsSuccessAndRegistersThePlugin() = runTest(StandardTestDispatcher()) {
        val port = FakePort()
        val recorded = mutableListOf<PluginRecord>()
        val vm = vm(port, this, recorded = recorded)
        vm.installPlugin(summary("a.b"))
        advanceUntilIdle()
        assertTrue(vm.install.value is InstallState.Done)
        assertEquals("a.b", recorded.single().id)
    }

    @Test
    fun installShowsEachRealStage() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply {
            stagesToEmit = jensen.poem.plugin.market.MarketInstallStage.values().toList()
        }
        val vm = vm(port, this)
        port.stateProbe = { vm.install.value }
        vm.installPlugin(summary("a.b"))
        advanceUntilIdle()
        val stages = port.seenStates.map { (it as InstallState.Running).stage }
        assertEquals(listOf(InstallStage.FetchInfo, InstallStage.Download, InstallStage.Verify, InstallStage.Install), stages)
        assertTrue(vm.install.value is InstallState.Done)
    }

    @Test
    fun yankedInstallShowsYankedFailure() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply { installResult = { _, _ -> Result.failure(MarketException(MarketErrors.YANKED, "y")) } }
        val vm = vm(port, this)
        vm.installPlugin(summary("a.b"))
        advanceUntilIdle()
        assertEquals(MarketFailure.Kind.YANKED, (vm.install.value as InstallState.Failed).failure.kind)
    }

    @Test
    fun installFailureShowsTheReason() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply {
            installResult = { _, _ -> Result.failure(MarketException("unknown_key", "not trusted")) }
        }
        val recorded = mutableListOf<PluginRecord>()
        val vm = vm(port, this, recorded = recorded)
        vm.installPlugin(summary("a.b"))
        advanceUntilIdle()
        val failed = vm.install.value as InstallState.Failed
        assertEquals(MarketFailure.Kind.KEY_UNTRUSTED, failed.failure.kind)
        assertTrue("a failed install must not be registered", recorded.isEmpty())
    }

    @Test
    fun nonSkillTypesAreRefusedLocallyWithoutCallingTheServer() = runTest(StandardTestDispatcher()) {
        val port = FakePort()
        val vm = vm(port, this)
        vm.installPlugin(summary("x.y", type = "mcp"))
        advanceUntilIdle()
        assertTrue(port.installs.isEmpty())
        assertEquals(MarketFailure.Kind.INCOMPATIBLE, (vm.install.value as InstallState.Failed).failure.kind)
    }

    @Test
    fun cancelReturnsToIdleAndDoesNotRecord() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply {
            installResult = { _, _ -> throw CancellationException("user cancelled") }
        }
        val recorded = mutableListOf<PluginRecord>()
        val vm = vm(port, this, recorded = recorded)
        vm.installPlugin(summary("a.b"))
        advanceUntilIdle()
        assertTrue(recorded.isEmpty())
    }

    @Test
    fun breakingUpdatesAreNotInstalledByUpdateAll() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply {
            updates = listOf(
                UpdateInfo("a.minor", "1.0.0", "1.1.0", breaking = false),
                UpdateInfo("a.major", "1.0.0", "2.0.0", breaking = true),
            )
        }
        val vm = vm(port, this)
        vm.refreshUpdates()
        var summary: MarketViewModel.BatchResult? = null
        vm.updateAll { summary = it }
        advanceUntilIdle()
        assertEquals(listOf("a.minor"), port.installs.map { it.first })
        assertEquals(listOf("a.major"), summary!!.skippedBreaking)
    }

    @Test
    fun updateAllContinuesAfterAFailureAndSummarises() = runTest(StandardTestDispatcher()) {
        val port = FakePort().apply {
            updates = listOf(
                UpdateInfo("a.one", "1.0.0", "1.0.1", breaking = false),
                UpdateInfo("a.two", "1.0.0", "1.0.2", breaking = false),
            )
            installResult = { id, _ -> if (id == "a.one") Result.failure(MarketException("bad_signature", "x")) else Result.success(PluginRecord(id, id, "1.0.2")) }
        }
        val vm = vm(port, this)
        vm.refreshUpdates()
        var summary: MarketViewModel.BatchResult? = null
        vm.updateAll { summary = it }
        advanceUntilIdle()
        assertEquals(listOf("a.one", "a.two"), port.installs.map { it.first })
        assertEquals(listOf("a.two"), summary!!.succeeded)
        assertEquals(listOf("a.one"), summary!!.failed.map { it.first })
        assertEquals(MarketFailure.Kind.SIGNATURE_MISMATCH, summary!!.failed.single().second.kind)
    }

    @Test
    fun onlySkillsAreInstallable() {
        assertTrue(MarketViewModel.isInstallable("skill"))
        for (t in listOf("mcp", "software", "theme", "language", "workflow", "agent", "output-style", "bundle")) {
            assertFalse(t, MarketViewModel.isInstallable(t))
        }
    }

    @Test
    fun updateDetectionUsesSemverNotStringOrder() {
        assertTrue(MarketViewModel.hasUpdate("1.9.0", "1.10.0"))
        assertFalse(MarketViewModel.hasUpdate("1.10.0", "1.9.0"))
        assertFalse(MarketViewModel.hasUpdate("1.0.0", "1.0.0"))
        assertFalse(MarketViewModel.hasUpdate("not-semver", "1.0.0"))
    }

    @Test
    fun searchQueryIsTrimmedAndEmptyIsOmitted() = runTest(StandardTestDispatcher()) {
        val port = FakePort()
        val vm = vm(port, this)
        vm.setQuery("   ")
        advanceUntilIdle()
        assertEquals(null, port.searches.last().query)
        vm.setQuery("  notes ")
        advanceUntilIdle()
        assertEquals("notes", port.searches.last().query)
    }
}
