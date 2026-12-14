package jensen.poem.computer

import jensen.poem.happy.link.AgentConnectionCredentials
import jensen.poem.happy.link.AgentConnectionException
import jensen.poem.happy.link.RequestCategory
import jensen.poem.happy.link.Transport
import jensen.poem.happy.link.TransportResponse
import jensen.poem.settings.FeatureFlagsCapsuleTest
import jensen.poem.settings.KeyCipher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ComputerHubTest {
    private class Plain : KeyCipher {
        override fun encrypt(plain: ByteArray) = plain
        override fun decrypt(data: ByteArray) = data
    }

    /** 按脚本回话的假电脑:[answer] 返回会话列表的 JSON,或抛错。 */
    private class FakeComputer(var answer: () -> TransportResponse) : Transport {
        var closed = 0
        var asked = 0
        override suspend fun request(method: String, path: String, credential: String, body: ByteArray?, headers: Map<String, String>, category: RequestCategory): TransportResponse {
            asked++
            return answer()
        }
        override suspend fun close() { closed++ }
    }

    private fun json(text: String) = TransportResponse(200, mapOf("content-type" to "application/json"), text.toByteArray())

    private val oneTask = """{"tasks":[{"id":"t1","name":"Fix bug","version":"1","agent":{"id":"a1","workspaceId":"w","status":"idle","version":"1","updatedAt":5}}],"bots":[]}"""

    private val creds = AgentConnectionCredentials("10.0.0.5", 4141, "dev", "tok")

    private fun TestScope.hub(computer: FakeComputer, prefs: FeatureFlagsCapsuleTest.MemoryPrefs = FeatureFlagsCapsuleTest.MemoryPrefs(), side: FeatureFlagsCapsuleTest.MemoryPrefs = FeatureFlagsCapsuleTest.MemoryPrefs()) =
        ComputerHub(ComputerStore(prefs, Plain()), backgroundScope, SideStore(side), makeTransport = { computer }, deviceName = "Pixel", retryMillis = 100)

    @Test fun withNothingPairedTheComputerSideAsksToPair() = runTest {
        val hub = hub(FakeComputer { json(oneTask) })
        hub.select(Side.Computer); runCurrent()
        assertEquals(ComputerList.NotPaired, hub.list.value)
    }

    @Test fun pairingThenSelectingComputerListsItsChats() = runTest {
        val c = FakeComputer { json(oneTask) }
        val hub = hub(c)
        hub.select(Side.Computer)
        hub.paired("Work PC", creds); runCurrent()
        val ready = hub.list.value as ComputerList.Ready
        assertEquals(listOf("a1"), ready.items.map { it.agentId })
        assertEquals("Work PC", hub.openComputer?.name)
    }

    @Test fun theChosenSideIsRememberedAcrossRestarts() = runTest {
        val side = FeatureFlagsCapsuleTest.MemoryPrefs()
        hub(FakeComputer { json(oneTask) }, side = side).select(Side.Computer)
        assertEquals(Side.Computer, hub(FakeComputer { json(oneTask) }, side = side).side.value)
    }

    @Test fun switchingBackToThePhoneStopsPollingTheComputer() = runTest {
        val c = FakeComputer { json(oneTask) }
        val hub = hub(c)
        hub.paired("PC", creds)
        hub.select(Side.Computer); runCurrent()
        val before = c.asked
        hub.select(Side.Phone)
        advanceTimeBy(120_000); runCurrent()
        assertEquals(before, c.asked)
    }

    @Test fun anUnreachableComputerShowsOfflineThenRecoversByItself() = runTest {
        var up = false
        val c = FakeComputer { if (up) json(oneTask) else throw AgentConnectionException(AgentConnectionException.Reason.Unavailable) }
        val hub = hub(c)
        hub.paired("PC", creds)
        hub.select(Side.Computer); runCurrent()
        assertEquals(ComputerList.Offline, hub.list.value)
        up = true
        val attempts = c.asked
        advanceTimeBy(29_999); runCurrent()
        assertEquals(attempts, c.asked)
        assertEquals(ComputerList.Offline, hub.list.value)
        advanceTimeBy(1); runCurrent()
        assertTrue(hub.list.value is ComputerList.Ready)
    }

    @Test fun aListThatWasShownStaysWhenTheNetworkDrops() = runTest {
        var up = true
        val c = FakeComputer { if (up) json(oneTask) else throw AgentConnectionException(AgentConnectionException.Reason.Unavailable) }
        val hub = hub(c)
        hub.paired("PC", creds)
        hub.select(Side.Computer); runCurrent()
        up = false
        advanceTimeBy(25_000); runCurrent()
        // 已经显示出来的列表不因为一次刷新失败就换成"离线"
        assertTrue(hub.list.value is ComputerList.Ready)
    }

    @Test fun aRevokedPhoneIsRememberedAndStopsPolling() = runTest {
        val c = FakeComputer { TransportResponse(401, emptyMap(), ByteArray(0)) }
        val hub = hub(c)
        hub.paired("PC", creds)
        hub.select(Side.Computer); runCurrent()
        assertEquals(ComputerList.Revoked, hub.list.value)
        assertTrue(hub.computers().single().revoked)
        val asked = c.asked
        advanceTimeBy(60_000); runCurrent()
        assertEquals(asked, c.asked)
    }

    @Test fun aSessionIsCreatedOnceAndSharedAndDroppedOnUnpair() = runTest {
        val c = FakeComputer { json(oneTask) }
        val hub = hub(c)
        val pc = hub.paired("PC", creds)
        val first = hub.session("a1")
        assertSame(first, hub.session("a1"))
        hub.unpair(pc.id)
        assertNull(hub.openComputer)
        assertEquals(emptyList<Computer>(), hub.computers())
        runCurrent()
        assertTrue("the transport is closed when the computer goes", c.closed >= 1)
    }

    @Test fun unpairingTheLastComputerGoesBackToNotPaired() = runTest {
        val hub = hub(FakeComputer { json(oneTask) })
        val pc = hub.paired("PC", creds)
        hub.select(Side.Computer); runCurrent()
        hub.unpair(pc.id); runCurrent()
        assertEquals(ComputerList.NotPaired, hub.list.value)
    }

    @Test fun credentialsLostWithTheKeystoreMeanPairAgain() = runTest {
        val prefs = FeatureFlagsCapsuleTest.MemoryPrefs()
        val store = ComputerStore(prefs, Plain())
        store.add("PC", creds, "c1")
        // 密钥库里的钥匙没了:解不开凭据
        val broken = ComputerStore(prefs, object : KeyCipher {
            override fun encrypt(plain: ByteArray) = plain
            override fun decrypt(data: ByteArray): ByteArray = error("key gone")
        })
        val hub = ComputerHub(broken, backgroundScope, SideStore(FeatureFlagsCapsuleTest.MemoryPrefs()), makeTransport = { FakeComputer { json(oneTask) } }, deviceName = "P", retryMillis = 100)
        hub.select(Side.Computer); runCurrent()
        assertEquals(ComputerList.Revoked, hub.list.value)
    }
}
