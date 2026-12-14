package jensen.poem.computer

import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.encodeBase64
import jensen.poem.happy.link.*
import jensen.poem.settings.FeatureFlagsCapsuleTest.MemoryPrefs
import jensen.poem.settings.KeyCipher
import java.io.IOException
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

/** Synthetic accounts and injected HTTP only; no sockets, Android device or real credentials. */
@OptIn(ExperimentalCoroutinesApi::class)
class RelayModelOwnershipTest {
    private val master = ByteArray(32) { it.toByte() }
    private val account = RelayAccount("https://models.example.invalid", encodeBase64(master, Base64Variant.Url), "fixture-token")
    private val incoming = SyncPayload(profiles = listOf(SyncProfile("incoming", apiKey = "fixture-incoming")))
    private val retained = SyncPayload(profiles = listOf(SyncProfile("retained", apiKey = "fixture-retained")))

    private class Http(private val reply: suspend () -> JsonObject) : RelayHttp {
        override suspend fun get(server: String, path: String, token: String?): JsonObject {
            assertEquals("/v1/kv/sync:models:v1", path)
            return reply()
        }
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject =
            error("Unexpected POST")
    }

    private data class Fixture(val store: ComputerStore, val models: ComputerModelsStore, val hub: ComputerHub)

    private fun TestScope.fixture(seed: Boolean = true, reply: suspend () -> JsonObject): Fixture {
        val store = ComputerStore(MemoryPrefs(), object : KeyCipher {
            override fun encrypt(plain: ByteArray) = plain.copyOf()
            override fun decrypt(data: ByteArray) = data.copyOf()
        }).apply { saveRelayAccount(account) }
        val models = ComputerModelsStore.inMemory().apply { if (seed) onSynced(retained, 7) }
        val hub = ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()), deviceName = "Fixture",
            relayHttp = Http(reply), modelsStore = models, clock = { 10 })
        return Fixture(store, models, hub)
    }

    private fun answer() = buildJsonObject {
        put("value", ModelSync.encryptPayload(incoming, ModelSync.syncKey(master)))
    }

    @Test fun identicalSavedCredentialsCannotInheritAnEarlierModelResponse() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, models, hub) = fixture { response.await() }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        store.saveRelayAccount(account)
        models.onSynced(retained, 20)
        val expected = models.state.value
        response.complete(answer())
        job.join()
        assertEquals(expected, models.state.value)
        assertEquals(account, hub.account)
    }

    @Test fun clearingAndRestoringIdenticalCredentialsCannotInheritAnOldRejection() = runTest {
        val response = CompletableDeferred<Unit>()
        val (store, models, hub) = fixture { response.await(); throw RelayException("fixture rejection", 401) }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        store.clearRelayAccount()
        store.saveRelayAccount(account)
        models.onSynced(retained, 20)
        val expected = models.state.value
        response.complete(Unit)
        job.join()
        assertEquals(account, hub.account)
        assertEquals(expected, models.state.value)
        assertNotEquals(ComputerList.Revoked, hub.list.value)
    }

    @Test fun aNewLoginWithTheSameMasterKeyCannotInheritAnEarlierModelResponse() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, models, hub) = fixture { response.await() }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        val newer = account.copy(token = "fixture-new-login")
        store.saveRelayAccount(newer)
        models.onSynced(retained, 20)
        val expected = models.state.value
        response.complete(answer())
        job.join()
        assertEquals(expected, models.state.value)
        assertEquals(newer, hub.account)
    }

    @Test fun obsoleteServerAndNetworkErrorsCannotChangeTheRestoredLogin() = runTest {
        for (error in listOf(RelayException("fixture rejection", 401), RelayException("fixture failure", 500), IOException("fixture offline"))) {
            val response = CompletableDeferred<Unit>()
            val (store, models, hub) = fixture { response.await(); throw error }
            val job = launch { hub.syncComputerModels() }
            runCurrent()
            store.saveRelayAccount(account)
            models.onSynced(retained, 20)
            val expected = models.state.value
            response.complete(Unit)
            job.join()
            assertEquals(account, hub.account)
            assertEquals(expected, models.state.value)
        }
    }

    @Test fun obsoleteEmptyOrUndecryptableModelsCannotChangeTheRestoredLoginStatus() = runTest {
        for (value in listOf(JsonObject(emptyMap()), buildJsonObject { put("value", "fixture-invalid-ciphertext") })) {
            val response = CompletableDeferred<JsonObject>()
            val (store, models, hub) = fixture { response.await() }
            val job = launch { hub.syncComputerModels() }
            runCurrent()
            store.saveRelayAccount(account)
            models.onSynced(retained, 20)
            val expected = models.state.value
            response.complete(value)
            job.join()
            assertEquals(expected, models.state.value)
        }
    }

    @Test fun cancellingAnObsoleteSyncCannotResetTheRestoredLoginStatus() = runTest {
        val (store, models, hub) = fixture { awaitCancellation() }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        store.saveRelayAccount(account)
        models.onSynced(retained, 20)
        val expected = models.state.value
        job.cancelAndJoin()
        assertEquals(expected, models.state.value)
    }

    @Test fun completedPasswordChangeInvalidatesTheEarlierModelRequest() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, models, hub) = fixture { response.await() }
        val snapshot = requireNotNull(store.captureRelayAccount())
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        assertTrue(store.completeRelayPasswordChange(snapshot, "fixture-password-token"))
        models.onSynced(retained, 20)
        val expected = models.state.value
        response.complete(answer())
        job.join()
        assertEquals(expected, models.state.value)
        assertEquals("fixture-password-token", hub.account?.token)
    }

    @Test fun cancelledTransportSuccessCannotPublishModels() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (_, models, hub) = fixture { withContext(NonCancellable) { response.await() } }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        job.cancel()
        response.complete(answer())
        job.join()
        assertTrue(job.isCancelled)
        assertEquals(retained, models.state.value.synced)
        assertEquals(retained.profiles, models.state.value.profiles)
        assertEquals(7L, models.state.value.syncedAt)
        assertEquals(ModelSyncStatus.Idle, models.state.value.status)
    }

    @Test fun cancelledTransportRejectionCannotClearCredentials() = runTest {
        val response = CompletableDeferred<Unit>()
        val (_, models, hub) = fixture {
            withContext(NonCancellable) { response.await() }
            throw RelayException("fixture rejection", 401)
        }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        job.cancel()
        response.complete(Unit)
        job.join()
        assertEquals(account, hub.account)
        assertNotEquals(ComputerList.Revoked, hub.list.value)
        assertEquals(ModelSyncStatus.Idle, models.state.value.status)
        assertEquals(retained, models.state.value.synced)
    }

    @Test fun cancelledTransportNotFoundCannotPublishNotSynced() = runTest {
        val response = CompletableDeferred<Unit>()
        val (_, models, hub) = fixture {
            withContext(NonCancellable) { response.await() }
            throw RelayException("fixture absent", 404)
        }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        job.cancel()
        response.complete(Unit)
        job.join()
        assertEquals(ModelSyncStatus.Idle, models.state.value.status)
        assertEquals(retained, models.state.value.synced)
    }

    @Test fun cancelledTransportNetworkErrorCannotPublishFailed() = runTest {
        val response = CompletableDeferred<Unit>()
        val (_, models, hub) = fixture {
            withContext(NonCancellable) { response.await() }
            throw IOException("fixture offline")
        }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        job.cancel()
        response.complete(Unit)
        job.join()
        assertEquals(ModelSyncStatus.Idle, models.state.value.status)
        assertEquals(account, hub.account)
    }

    @Test fun ordinaryTokenRenewalKeepsThePendingModelSyncValid() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, models, hub) = fixture { response.await() }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        assertTrue(store.renewRelayToken(requireNotNull(store.captureRelayAccount()), "fixture-renewed"))
        response.complete(answer())
        job.join()
        assertEquals(incoming, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
        assertEquals("fixture-renewed", hub.account?.token)
    }

    @Test fun rejectedOldTokenCannotRevokeAnOrdinaryRenewal() = runTest {
        val response = CompletableDeferred<Unit>()
        val (store, models, hub) = fixture { response.await(); throw RelayException("fixture old token", 401) }
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        assertTrue(store.renewRelayToken(requireNotNull(store.captureRelayAccount()), "fixture-renewed"))
        response.complete(Unit)
        job.join()
        assertEquals("fixture-renewed", hub.account?.token)
        assertNotEquals(ComputerList.Revoked, hub.list.value)
        assertEquals(ModelSyncStatus.Failed, models.state.value.status)
    }

    @Test fun currentRejectionLeavesModelStatusAtNoAccount() = runTest {
        val (_, models, hub) = fixture { throw RelayException("fixture rejection", 401) }
        hub.syncComputerModels()
        assertNull(hub.account)
        assertEquals(ComputerList.Revoked, hub.list.value)
        assertEquals(ModelSyncStatus.NoAccount, models.state.value.status)
    }

    @Test fun currentNetworkFailureKeepsCredentialsAndCachedProfiles() = runTest {
        val (_, models, hub) = fixture { throw IOException("fixture offline") }
        hub.syncComputerModels()
        assertEquals(account, hub.account)
        assertEquals(retained, models.state.value.synced)
        assertEquals(retained.profiles, models.state.value.profiles)
        assertEquals(ModelSyncStatus.Failed, models.state.value.status)
    }

    @Test fun currentSuccessfulSyncStillSeedsImportedProfiles() = runTest {
        val (_, models, hub) = fixture(seed = false) { answer() }
        hub.syncComputerModels()
        assertEquals(incoming, models.state.value.synced)
        assertEquals(incoming.profiles, models.state.value.profiles)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }
}
