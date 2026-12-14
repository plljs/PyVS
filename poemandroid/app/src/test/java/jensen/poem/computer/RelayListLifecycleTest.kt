package jensen.poem.computer

import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.AccountEncryption
import jensen.poem.happy.crypto.encodeBase64
import jensen.poem.happy.link.*
import jensen.poem.settings.FeatureFlagsCapsuleTest.MemoryPrefs
import jensen.poem.settings.KeyCipher
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

/** Injected HTTP/transport only. Socket scopes are cancelled before a connection can start. */
@OptIn(ExperimentalCoroutinesApi::class)
class RelayListLifecycleTest {
    private val master = ByteArray(32) { it.toByte() }
    private val old = RelayAccount("https://relay.example.invalid", encodeBase64(master, Base64Variant.Url), "old-fixture-token")
    private val newer = old.copy(secret = encodeBase64(ByteArray(32) { 7 }, Base64Variant.Url), token = "new-fixture-token")
    private val emptySessions = buildJsonObject { put("sessions", JsonArray(emptyList())) }
    private val creds = AgentConnectionCredentials("192.0.2.1", 4141, "fixture", "fixture-token")
    private val directReady = TransportResponse(200, emptyMap(),
        """{"tasks":[{"id":"t","name":"Fixture","version":"1","agent":{"id":"a","workspaceId":"w","status":"idle","version":"1","updatedAt":5}}],"bots":[]}""".toByteArray())

    private class Http(val read: suspend (String, String, String?) -> JsonObject) : RelayHttp {
        override suspend fun get(server: String, path: String, token: String?) = read(server, path, token)
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject =
            error("Unexpected POST")
    }

    private data class Fixture(val store: ComputerStore, val models: ComputerModelsStore,
        val hub: ComputerHub, val connections: List<RelayAccount>)

    private fun TestScope.fixture(
        account: RelayAccount? = old,
        direct: suspend () -> TransportResponse = { error("Unexpected direct request") },
        read: suspend (String, String, String?) -> JsonObject = { _, _, _ -> emptySessions },
    ): Fixture {
        val store = ComputerStore(MemoryPrefs(), object : KeyCipher {
            override fun encrypt(plain: ByteArray) = plain.copyOf()
            override fun decrypt(data: ByteArray) = data.copyOf()
        }).apply { account?.let(::saveRelayAccount) }
        val models = ComputerModelsStore.inMemory()
        val connections = mutableListOf<RelayAccount>()
        val stoppedSocketScope = CoroutineScope(backgroundScope.coroutineContext + Job().apply { cancel() })
        val hub = ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()),
            makeTransport = { object : Transport {
                override suspend fun request(method: String, path: String, credential: String, body: ByteArray?,
                    headers: Map<String, String>, category: RequestCategory) = direct()
                override suspend fun close() = Unit
            } }, deviceName = "Fixture", relayHttp = Http(read), modelsStore = models,
            makeConnection = { snapshot, _ ->
                connections += snapshot
                RelayConnection(snapshot, stoppedSocketScope)
            }, relayDiagnostic = { _, _ -> })
        return Fixture(store, models, hub, connections)
    }

    private suspend fun ComputerHub.tryComputerCall() {
        assertTrue(runCatching { callComputer("fixture") }.exceptionOrNull() is RelayException)
    }

    @Test fun unchangedCredentialsReuseTheSameRelay() = runTest {
        val f = fixture()
        f.hub.tryComputerCall()
        f.hub.tryComputerCall()
        assertEquals(listOf(old), f.connections)
    }

    @Test fun aRenewedTokenReplacesTheSameServersCachedRelay() = runTest {
        val used = mutableListOf<String?>()
        val f = fixture(read = { _, _, token -> used += token; emptySessions })
        f.hub.tryComputerCall()
        val renewed = old.copy(token = "renewed-fixture-token")
        f.store.saveRelayAccount(renewed)
        f.hub.tryComputerCall()
        assertEquals(listOf(old.token, renewed.token), used.distinct())
        assertEquals(listOf(old, renewed), f.connections)
    }

    @Test fun aDifferentMasterKeyReplacesTheSameServersCachedRelay() = runTest {
        val changed = newer.copy(token = old.token)
        val f = fixture()
        f.hub.tryComputerCall()
        f.store.saveRelayAccount(changed)
        f.hub.tryComputerCall()
        assertEquals(listOf(old.secret, changed.secret), f.connections.map { it.secret })
    }

    @Test fun aCachedRelayCannotMakeCallsAfterItsAccountWasCleared() = runTest {
        var calls = 0
        val f = fixture(read = { _, _, _ -> calls++; emptySessions })
        f.hub.tryComputerCall()
        val before = calls
        f.store.clearRelayAccount()
        f.hub.tryComputerCall()
        assertEquals(before, calls)
    }

    @Test fun aCancelledListCannotClearTheNewerSessionsDecryptionCache() = runTest {
        val encryption = AccountEncryption.create(master)
        val key = ByteArray(32) { 9 }
        val fresh = buildJsonObject { put("sessions", buildJsonArray {
            add(buildJsonObject {
                put("id", "fresh")
                put("dataEncryptionKey", encodeBase64(encryption.encryptDataEncryptionKey(key)))
                put("metadata", encryption.dataKeyCipher(key).encryptToBase64(buildJsonObject { put("name", "Fixture") }))
            })
        }) }
        val first = CompletableDeferred<JsonObject>()
        var calls = 0
        val f = fixture(read = { _, _, _ ->
            if (calls++ == 0) withContext(NonCancellable) { first.await() } else fresh
        })
        f.hub.select(Side.Computer); runCurrent()
        f.hub.refresh(); runCurrent()
        // Session fetches are serialized; the refreshed request waits for the cancelled transport.
        assertEquals(ComputerList.Loading, f.hub.list.value)
        first.complete(emptySessions); runCurrent()
        assertTrue("the refreshed request must fetch the new session", calls >= 2)
        assertEquals(ComputerList.Offline, f.hub.list.value)
        assertTrue("the refreshed session must remain openable", runCatching { f.hub.session("fresh") }.isSuccess)
    }

    @Test fun aLateRelayRejectionCannotClearANewerLogin() = runTest {
        val first = CompletableDeferred<Unit>()
        val f = fixture(read = { _, _, token ->
            if (token == old.token) withContext(NonCancellable) { first.await(); throw RelayException("obsolete fixture", 401) }
            else emptySessions
        })
        f.hub.select(Side.Computer); runCurrent()
        f.store.saveRelayAccount(newer)
        f.hub.refresh(); runCurrent()
        first.complete(Unit); runCurrent()
        assertEquals(newer, f.hub.account)
        assertEquals(ComputerList.Offline, f.hub.list.value)
        assertEquals(listOf(old, newer), f.connections)
    }

    @Test fun aLateRelaySuccessCannotReplaceAPendingNewRefresh() = runTest {
        val first = CompletableDeferred<JsonObject>()
        val later = CompletableDeferred<JsonObject>()
        var oldCalls = 0
        val f = fixture(read = { _, _, token ->
            if (token != old.token) later.await()
            else if (oldCalls++ == 0) withContext(NonCancellable) { first.await() }
            else emptySessions
        })
        f.hub.select(Side.Computer); runCurrent()
        f.store.saveRelayAccount(newer)
        f.hub.manualRefresh(); runCurrent()
        first.complete(emptySessions); runCurrent()
        assertEquals(ComputerList.Loading, f.hub.list.value)
        assertTrue(f.hub.refreshing.value)
        later.complete(emptySessions); runCurrent()
    }

    @Test fun aLateRelayFailureCannotCompleteAPendingNewRefresh() = runTest {
        for (failure in listOf(RelayException("obsolete fixture", 500), java.io.IOException("fixture offline"))) {
            val first = CompletableDeferred<Unit>()
            val later = CompletableDeferred<JsonObject>()
            val f = fixture(read = { _, _, token ->
                if (token == old.token) withContext(NonCancellable) { first.await(); throw failure }
                else later.await()
            })
            f.hub.select(Side.Computer); runCurrent()
            f.store.saveRelayAccount(newer)
            f.hub.manualRefresh(); runCurrent()
            first.complete(Unit); runCurrent()
            val state = f.hub.list.value
            val refreshing = f.hub.refreshing.value
            later.complete(emptySessions); runCurrent()
            assertEquals(ComputerList.Loading, state)
            assertTrue(refreshing)
        }
    }

    @Test fun switchingToPhoneDiscardsALateDirectListResult() = runTest {
        val first = CompletableDeferred<TransportResponse>()
        val f = fixture(account = null, direct = { withContext(NonCancellable) { first.await() } })
        f.hub.paired("Fixture", creds)
        f.hub.select(Side.Computer); runCurrent()
        f.hub.select(Side.Phone)
        first.complete(directReady); runCurrent()
        assertEquals(ComputerList.Loading, f.hub.list.value)
    }

    @Test fun anUnpairedComputerCannotRevokeTheListWithALateResponse() = runTest {
        val first = CompletableDeferred<TransportResponse>()
        val f = fixture(account = null, direct = { withContext(NonCancellable) { first.await() } })
        val computer = f.hub.paired("Fixture", creds)
        f.hub.select(Side.Computer); runCurrent()
        f.hub.unpair(computer.id)
        first.complete(TransportResponse(401, emptyMap(), ByteArray(0))); runCurrent()
        assertEquals(ComputerList.NotPaired, f.hub.list.value)
        assertTrue(f.hub.computers().isEmpty())
    }

    @Test fun aLateDirectResponseCannotOverwriteANewerRelayRefresh() = runTest {
        val first = CompletableDeferred<TransportResponse>()
        val later = CompletableDeferred<JsonObject>()
        val f = fixture(account = null, direct = { withContext(NonCancellable) { first.await() } },
            read = { _, _, _ -> later.await() })
        f.hub.paired("Fixture", creds)
        f.hub.select(Side.Computer); runCurrent()
        f.store.saveRelayAccount(newer)
        f.hub.manualRefresh(); runCurrent()
        first.complete(directReady); runCurrent()
        val state = f.hub.list.value
        val refreshing = f.hub.refreshing.value
        later.complete(emptySessions); runCurrent()
        assertEquals(ComputerList.Loading, state)
        assertTrue(refreshing)
    }

    @Test fun aCurrentListRejectionInvalidatesThePendingModelSync() = runTest {
        val pending = CompletableDeferred<JsonObject>()
        val f = fixture(read = { _, path, _ ->
            if (path == "/v1/sessions") throw RelayException("fixture revoked", 401)
            else pending.await()
        })
        val sync = launch { f.hub.syncComputerModels() }; runCurrent()
        f.hub.select(Side.Computer); runCurrent()
        assertNull(f.hub.account)
        assertEquals(ComputerList.Revoked, f.hub.list.value)
        val payload = SyncPayload(profiles = listOf(SyncProfile("retained")))
        f.store.saveRelayAccount(old)
        f.models.onSynced(payload, 2)
        pending.complete(buildJsonObject { put("value", ModelSync.encryptPayload(SyncPayload(), ModelSync.syncKey(master))) })
        sync.join()
        assertEquals(payload, f.models.state.value.synced)
    }

    @Test fun aTokenRenewedDuringAListRequestIsRetriedWithoutRevokingTheAccount() = runTest {
        lateinit var store: ComputerStore
        val renewed = old.copy(token = "renewed-fixture-token")
        val f = fixture(read = { _, _, token ->
            if (token == old.token) {
                store.saveRelayAccount(renewed)
                throw RelayException("obsolete fixture token", 401)
            }
            emptySessions
        })
        store = f.store
        f.hub.select(Side.Computer); runCurrent()
        assertEquals(renewed, f.hub.account)
        assertEquals(ComputerList.Offline, f.hub.list.value)
        assertEquals(listOf(old, renewed), f.connections)
    }
}
