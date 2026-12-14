package jensen.poem.computer

import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.encodeBase64
import jensen.poem.happy.link.*
import jensen.poem.settings.FeatureFlagsCapsuleTest.MemoryPrefs
import jensen.poem.settings.KeyCipher
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

/** All requests are in-memory fixtures; no server or real account is contacted. */
@OptIn(ExperimentalCoroutinesApi::class)
class RelayAccountLifecycleTest {
    private val master = ByteArray(32) { it.toByte() }
    private val old = RelayAccount("https://old.example.invalid", encodeBase64(master, Base64Variant.Url), "old-fixture-token")
    private val newer = RelayAccount("https://new.example.invalid", encodeBase64(ByteArray(32) { 7 }, Base64Variant.Url), "new-fixture-token")
    private val oldPayload = SyncPayload(profiles = listOf(SyncProfile("old", apiKey = "old-fixture-key")))
    private val newPayload = SyncPayload(profiles = listOf(SyncProfile("new", apiKey = "new-fixture-key")))

    private class Http(
        val read: suspend () -> JsonObject = { error("Unexpected GET") },
        val write: suspend (String, JsonObject) -> JsonObject = { _, _ -> error("Unexpected POST") },
    ) : RelayHttp {
        override suspend fun get(server: String, path: String, token: String?) = read()
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = write(path, body)
    }

    private fun TestScope.fixture(http: RelayHttp): Triple<ComputerStore, ComputerModelsStore, ComputerHub> {
        val store = ComputerStore(MemoryPrefs(), object : KeyCipher {
            override fun encrypt(plain: ByteArray) = plain.copyOf()
            override fun decrypt(data: ByteArray) = data.copyOf()
        }).apply { saveRelayAccount(old) }
        val models = ComputerModelsStore.inMemory()
        val hub = ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()), deviceName = "Fixture",
            relayHttp = http, modelsStore = models)
        return Triple(store, models, hub)
    }

    @Test fun cancelledRemoteLogoutStillClearsTheLocalAccount() = runTest {
        val started = CompletableDeferred<Unit>()
        val (_, _, hub) = fixture(Http(write = { path, _ ->
            assertEquals("/v1/account/logout", path)
            started.complete(Unit)
            awaitCancellation()
        }))
        val job = launch { hub.signOut() }
        started.await()
        job.cancelAndJoin()
        assertNull(hub.account)
        assertFalse(hub.hasRelay)
        assertEquals(ComputerList.NotPaired, hub.list.value)
    }

    @Test fun aLateLogoutResponseDoesNotRemoveANewerLogin() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, _, hub) = fixture(Http(write = { _, _ -> response.await() }))
        val job = launch { hub.signOut() }
        runCurrent()
        store.saveRelayAccount(newer)
        response.complete(JsonObject(emptyMap()))
        job.join()
        assertEquals(newer, hub.account)
    }

    @Test fun anOldAccountRejectionDoesNotRevokeANewerLogin() = runTest {
        val response = CompletableDeferred<Unit>()
        val (store, _, hub) = fixture(Http(read = { response.await(); throw RelayException("fixture revoked", 401) }))
        val request = async { runCatching { hub.accountCall { it.me() } }.exceptionOrNull() }
        runCurrent()
        store.saveRelayAccount(newer)
        response.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertEquals(newer, hub.account)
        assertNotEquals(ComputerList.Revoked, hub.list.value)
    }

    @Test fun theCurrentAccountRejectionStillClearsItsCredentials() = runTest {
        val (_, _, hub) = fixture(Http(read = { throw RelayException("fixture revoked", 401) }))
        assertTrue(runCatching { hub.accountCall { it.me() } }.exceptionOrNull() is RelayException)
        assertNull(hub.account)
        assertEquals(ComputerList.Revoked, hub.list.value)
    }

    @Test fun anOldModelSyncCannotOverwriteTheNewAccountsSyncedModels() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, models, hub) = fixture(Http(read = { response.await() }))
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        store.saveRelayAccount(newer)
        models.onSynced(newPayload, 2)
        response.complete(buildJsonObject { put("value", ModelSync.encryptPayload(oldPayload, ModelSync.syncKey(master))) })
        job.join()
        assertEquals(newPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
        assertEquals(newer, hub.account)
    }

    @Test fun anOldModelSyncRejectionDoesNotClearTheNewAccountOrItsStatus() = runTest {
        val response = CompletableDeferred<Unit>()
        val (store, models, hub) = fixture(Http(read = { response.await(); throw RelayException("fixture revoked", 401) }))
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        store.saveRelayAccount(newer)
        models.onSynced(newPayload, 2)
        response.complete(Unit)
        job.join()
        assertEquals(newer, hub.account)
        assertEquals(newPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    @Test fun cancellingAnOldModelSyncDoesNotResetTheNewAccountsStatus() = runTest {
        val (store, models, hub) = fixture(Http(read = { awaitCancellation() }))
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        store.saveRelayAccount(newer)
        models.onSynced(newPayload, 2)
        job.cancelAndJoin()
        assertEquals(newPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    @Test fun theCurrentAccountModelSyncStillDecryptsAndSeedsProfiles() = runTest {
        val (_, models, hub) = fixture(Http(read = {
            buildJsonObject { put("value", ModelSync.encryptPayload(oldPayload, ModelSync.syncKey(master))) }
        }))
        hub.syncComputerModels()
        assertEquals(oldPayload, models.state.value.synced)
        assertEquals(oldPayload.profiles, models.state.value.profiles)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    @Test fun tokenRenewalForTheSameIdentityDoesNotDiscardAValidModelSync() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, models, hub) = fixture(Http(read = { response.await() }))
        val job = launch { hub.syncComputerModels() }
        runCurrent()
        val renewed = old.copy(token = "renewed-fixture-token")
        assertTrue(store.renewRelayToken(requireNotNull(store.captureRelayAccount()), renewed.token))
        response.complete(buildJsonObject { put("value", ModelSync.encryptPayload(oldPayload, ModelSync.syncKey(master))) })
        job.join()
        assertEquals(renewed, hub.account)
        assertEquals(oldPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    private fun modelAnswer(payload: SyncPayload) = buildJsonObject {
        put("value", ModelSync.encryptPayload(payload, ModelSync.syncKey(master)))
    }

    @Test fun anEarlierSyncCannotOverwriteALaterSyncForTheSameAccount() = runTest {
        val first = CompletableDeferred<JsonObject>()
        var calls = 0
        val (_, models, hub) = fixture(Http(read = { if (calls++ == 0) first.await() else modelAnswer(newPayload) }))
        val earlier = launch { hub.syncComputerModels() }
        runCurrent()
        hub.syncComputerModels()
        first.complete(modelAnswer(oldPayload))
        earlier.join()
        assertEquals(newPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    @Test fun anEarlierSyncRejectionCannotRevokeTheAccountAfterALaterSyncSucceeds() = runTest {
        val first = CompletableDeferred<Unit>()
        var calls = 0
        val (_, models, hub) = fixture(Http(read = {
            if (calls++ == 0) { first.await(); throw RelayException("obsolete fixture token", 401) }
            modelAnswer(newPayload)
        }))
        val earlier = launch { hub.syncComputerModels() }
        runCurrent()
        hub.syncComputerModels()
        first.complete(Unit)
        earlier.join()
        assertEquals(old, hub.account)
        assertEquals(newPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    @Test fun anEarlierSyncFailureCannotReplaceALaterSuccessStatus() = runTest {
        for (failure in listOf(RelayException("obsolete fixture error", 500), java.io.IOException("fixture offline"))) {
            val first = CompletableDeferred<Unit>()
            var calls = 0
            val (_, models, hub) = fixture(Http(read = {
                if (calls++ == 0) { first.await(); throw failure }
                modelAnswer(newPayload)
            }))
            val earlier = launch { hub.syncComputerModels() }
            runCurrent()
            hub.syncComputerModels()
            first.complete(Unit)
            earlier.join()
            assertEquals(newPayload, models.state.value.synced)
            assertEquals(ModelSyncStatus.Synced, models.state.value.status)
        }
    }

    @Test fun cancellingAnEarlierSyncDoesNotResetALaterPendingSync() = runTest {
        val second = CompletableDeferred<JsonObject>()
        var calls = 0
        val (_, models, hub) = fixture(Http(read = { if (calls++ == 0) awaitCancellation() else second.await() }))
        val earlier = launch { hub.syncComputerModels() }
        runCurrent()
        val later = launch { hub.syncComputerModels() }
        runCurrent()
        earlier.cancelAndJoin()
        assertEquals(ModelSyncStatus.Syncing, models.state.value.status)
        second.complete(modelAnswer(newPayload))
        later.join()
        assertEquals(newPayload, models.state.value.synced)
    }

    @Test fun cancellingAnEarlierSyncDoesNotResetALaterCompletedSync() = runTest {
        var calls = 0
        val (_, models, hub) = fixture(Http(read = { if (calls++ == 0) awaitCancellation() else modelAnswer(newPayload) }))
        val earlier = launch { hub.syncComputerModels() }
        runCurrent()
        hub.syncComputerModels()
        earlier.cancelAndJoin()
        assertEquals(newPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    @Test fun earlierEmptyOrUndecryptableResponsesCannotReplaceALaterSuccess() = runTest {
        for (answer in listOf(JsonObject(emptyMap()), buildJsonObject { put("value", "not ciphertext") })) {
            val first = CompletableDeferred<JsonObject>()
            var calls = 0
            val (_, models, hub) = fixture(Http(read = { if (calls++ == 0) first.await() else modelAnswer(newPayload) }))
            val earlier = launch { hub.syncComputerModels() }
            runCurrent()
            hub.syncComputerModels()
            first.complete(answer)
            earlier.join()
            assertEquals(newPayload, models.state.value.synced)
            assertEquals(ModelSyncStatus.Synced, models.state.value.status)
        }
    }

    @Test fun forgettingTheAccountInvalidatesPendingSyncEvenIfTheSameCredentialsAreRestored() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, models, hub) = fixture(Http(read = { response.await() }))
        val earlier = launch { hub.syncComputerModels() }
        runCurrent()
        hub.forgetRelay()
        store.saveRelayAccount(old)
        models.onSynced(newPayload, 2)
        response.complete(modelAnswer(oldPayload))
        earlier.join()
        assertEquals(newPayload, models.state.value.synced)
        assertEquals(ModelSyncStatus.Synced, models.state.value.status)
    }

    @Test fun aCompletedOldPasswordChangeDoesNotReplaceANewerLogin() = runTest {
        val salt = ByteArray(16) { 3 }
        val keys = LoginCrypto.derive("old-fixture-password", salt, 100_000)
        val completed = CompletableDeferred<Unit>()
        val changed = CompletableDeferred<Unit>()
        val (store, _, hub) = fixture(Http(write = { path, _ -> when (path) {
            "/v1/login/salt" -> buildJsonObject { put("salt", encodeBase64(salt)); put("iterations", 100_000) }
            "/v1/login/secret" -> buildJsonObject {
                put("salt", encodeBase64(salt)); put("iterations", 100_000)
                put("wrappedSecret", LoginCrypto.wrap(master, keys.wrapKey))
            }
            "/v1/login/password" -> {
                changed.complete(Unit)
                completed.await()
                buildJsonObject { put("token", "updated-old-fixture-token") }
            }
            else -> error("Unexpected fixture path: $path")
        } }))
        val job = launch { hub.changePassword("fixture-user", "old-fixture-password", "new-fixture-password") }
        changed.await()
        store.saveRelayAccount(newer)
        completed.complete(Unit)
        job.join()
        assertEquals(newer, hub.account)
    }
}
