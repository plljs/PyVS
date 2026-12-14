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

/** Explicit model import uses only the current successful synthetic response. No sockets. */
@OptIn(ExperimentalCoroutinesApi::class)
class RelayModelImportTest {
    private val master = ByteArray(32) { it.toByte() }
    private val account = RelayAccount("https://models.example.invalid",
        encodeBase64(master, Base64Variant.Url), "fixture-token")
    private val remote = SyncProfile("shared", name = "Fresh computer value", apiKey = "fixture-fresh-key",
        model = "model-new", extra = buildJsonObject { put("future", "keep") })
    private val cached = remote.copy(name = "Old cached value", apiKey = "fixture-old-key")
    private val own = SyncProfile("phone", name = "Phone only", apiKey = "fixture-phone-key")
    private val incoming = SyncPayload(device = "Fixture PC", profiles = listOf(remote))

    private class Http(val reply: suspend () -> JsonObject) : RelayHttp {
        var calls = 0
        override suspend fun get(server: String, path: String, token: String?): JsonObject {
            assertEquals("/v1/kv/sync:models:v1", path)
            calls++
            return reply()
        }
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject =
            error("Unexpected POST")
    }

    private val cipher = object : KeyCipher {
        override fun encrypt(plain: ByteArray) = plain.map { (it.toInt() xor 0x55).toByte() }.toByteArray()
        override fun decrypt(data: ByteArray) = data.map { (it.toInt() xor 0x55).toByte() }.toByteArray()
    }

    private class Backing {
        var disk: String? = null
        var writes = 0
        var failure: Exception? = null
        fun save(value: String) {
            failure?.let { throw it }
            disk = value
            writes++
        }
    }

    private data class Fixture(val store: ComputerStore, val models: ComputerModelsStore,
        val hub: ComputerHub, val backing: Backing, val http: Http)

    private fun TestScope.fixture(seed: Boolean = true, reply: suspend () -> JsonObject): Fixture {
        val store = ComputerStore(MemoryPrefs(), cipher).apply { saveRelayAccount(account) }
        val backing = Backing()
        val models = ComputerModelsStore({ backing.disk }, backing::save, cipher)
        val http = Http(reply)
        val hub = ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()), deviceName = "Fixture",
            relayHttp = http, modelsStore = models, clock = { 10 })
        if (seed) {
            models.onSynced(SyncPayload(profiles = listOf(cached)), 1)
            models.saveProfile(cached.copy(name = "Phone edit", apiKey = ""))
            models.saveProfile(own)
            models.select(requireNotNull(hub.modelAccountKey()), ComputerModelPick("shared", "model-local"))
        }
        backing.writes = 0
        return Fixture(store, models, hub, backing, http)
    }

    private fun answer(payload: SyncPayload = incoming) = buildJsonObject {
        put("value", ModelSync.encryptPayload(payload, ModelSync.syncKey(master)))
    }

    @Test fun currentExplicitImportPublishesFreshCacheAndProfilesInOneWrite() = runTest {
        val f = fixture { answer() }
        val selections = f.models.state.value.selections
        f.hub.syncComputerModels(importProfiles = true)
        assertEquals(listOf(remote, own), f.models.state.value.profiles)
        assertEquals(incoming, f.models.state.value.synced)
        assertEquals(selections, f.models.state.value.selections)
        assertEquals(1, f.backing.writes)
        val reopened = ComputerModelsStore({ f.backing.disk }, {}, cipher).state.value
        assertEquals(f.models.state.value.copy(status = ModelSyncStatus.Idle), reopened)
    }

    @Test fun failedNetworkOrServerResponseDoesNotImportTheOldCache() = runTest {
        for (failure in listOf(IOException("fixture offline"), RelayException("fixture error", 500))) {
            val f = fixture { throw failure }
            val before = f.models.state.value
            val disk = f.backing.disk
            f.hub.syncComputerModels(importProfiles = true)
            assertEquals(before.profiles, f.models.state.value.profiles)
            assertEquals(before.selections, f.models.state.value.selections)
            assertEquals(disk, f.backing.disk)
            assertEquals(0, f.backing.writes)
            assertEquals(ModelSyncStatus.Failed, f.models.state.value.status)
        }
    }

    @Test fun missingRemoteValueDoesNotImportTheOldCache() = runTest {
        for (notFound in listOf(true, false)) {
            val f = fixture {
                if (notFound) throw RelayException("fixture missing", 404)
                JsonObject(emptyMap())
            }
            val before = f.models.state.value
            f.hub.syncComputerModels(importProfiles = true)
            assertEquals(before.profiles, f.models.state.value.profiles)
            assertEquals(before.synced, f.models.state.value.synced)
            assertEquals(0, f.backing.writes)
            assertEquals(ModelSyncStatus.NotSynced, f.models.state.value.status)
        }
    }

    @Test fun anUndecryptableValueDoesNotImportTheOldCache() = runTest {
        val f = fixture { buildJsonObject { put("value", "fixture-not-ciphertext") } }
        val before = f.models.state.value
        f.hub.syncComputerModels(importProfiles = true)
        assertEquals(before.profiles, f.models.state.value.profiles)
        assertEquals(before.synced, f.models.state.value.synced)
        assertEquals(0, f.backing.writes)
        assertEquals(ModelSyncStatus.KeyMismatch, f.models.state.value.status)
    }

    @Test fun aSignedOutImportDoesNotReadOrImportTheOldCache() = runTest {
        val f = fixture { error("Signed out must not fetch") }
        val before = f.models.state.value
        f.hub.forgetRelay()
        f.hub.syncComputerModels(importProfiles = true)
        assertEquals(before.profiles, f.models.state.value.profiles)
        assertEquals(0, f.backing.writes)
        assertEquals(0, f.http.calls)
        assertEquals(ModelSyncStatus.NoAccount, f.models.state.value.status)
    }

    @Test fun aCancelledExplicitImportCannotPublishALateSuccessfulResponse() = runTest {
        val entered = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val f = fixture {
            entered.complete(Unit)
            withContext(NonCancellable) { release.await() }
            answer()
        }
        val before = f.models.state.value
        val disk = f.backing.disk
        val job = launch { f.hub.syncComputerModels(importProfiles = true) }
        entered.await()
        job.cancel()
        release.complete(Unit)
        job.join()
        assertEquals(before.profiles, f.models.state.value.profiles)
        assertEquals(before.synced, f.models.state.value.synced)
        assertEquals(disk, f.backing.disk)
        assertEquals(0, f.backing.writes)
        assertEquals(ModelSyncStatus.Idle, f.models.state.value.status)
    }

    @Test fun signingOutDuringTheFetchPreventsImportingItsResponse() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val f = fixture { response.await() }
        val before = f.models.state.value
        val job = launch { f.hub.syncComputerModels(importProfiles = true) }
        runCurrent()
        f.hub.forgetRelay()
        response.complete(answer())
        job.join()
        assertEquals(before.profiles, f.models.state.value.profiles)
        assertEquals(before.synced, f.models.state.value.synced)
        assertEquals(0, f.backing.writes)
        assertEquals(ModelSyncStatus.NoAccount, f.models.state.value.status)
    }

    @Test fun anOlderExplicitImportCannotImportALaterBackgroundSyncsCache() = runTest {
        val first = CompletableDeferred<JsonObject>()
        var calls = 0
        val later = SyncPayload(profiles = listOf(remote.copy(name = "Later background cache")))
        val f = fixture { if (calls++ == 0) first.await() else answer(later) }
        val profiles = f.models.state.value.profiles
        val earlier = launch { f.hub.syncComputerModels(importProfiles = true) }
        runCurrent()
        f.hub.syncComputerModels()
        first.complete(answer())
        earlier.join()
        assertEquals(profiles, f.models.state.value.profiles)
        assertEquals(later, f.models.state.value.synced)
        assertEquals(1, f.backing.writes)
    }

    @Test fun failedPublicationKeepsPriorProfilesAndCacheAndCanBeRetried() = runTest {
        val f = fixture { answer() }
        val before = f.models.state.value
        val disk = f.backing.disk
        f.backing.failure = IllegalStateException("fixture persistence failure")
        f.hub.syncComputerModels(importProfiles = true)
        assertEquals(before.profiles, f.models.state.value.profiles)
        assertEquals(before.synced, f.models.state.value.synced)
        assertEquals(before.syncedAt, f.models.state.value.syncedAt)
        assertEquals(before.selections, f.models.state.value.selections)
        assertEquals(disk, f.backing.disk)
        assertEquals(0, f.backing.writes)
        assertEquals(ModelSyncStatus.Failed, f.models.state.value.status)
        f.backing.failure = null
        f.hub.syncComputerModels(importProfiles = true)
        assertEquals(listOf(remote, own), f.models.state.value.profiles)
        assertEquals(1, f.backing.writes)
        assertEquals(ModelSyncStatus.Synced, f.models.state.value.status)
    }

    @Test fun backgroundSyncStillRefreshesOnlyTheCacheAfterInitialisation() = runTest {
        val f = fixture { answer() }
        val profiles = f.models.state.value.profiles
        f.hub.syncComputerModels()
        assertEquals(profiles, f.models.state.value.profiles)
        assertEquals(incoming, f.models.state.value.synced)
        assertEquals(1, f.backing.writes)
    }

    @Test fun aSuccessfulEmptyPayloadDoesNotDeleteLocalProfiles() = runTest {
        val payload = SyncPayload(profiles = emptyList())
        val f = fixture { answer(payload) }
        val before = f.models.state.value
        f.hub.syncComputerModels(importProfiles = true)
        assertEquals(before.profiles, f.models.state.value.profiles)
        assertEquals(before.selections, f.models.state.value.selections)
        assertEquals(payload, f.models.state.value.synced)
        assertEquals(1, f.backing.writes)
    }

    @Test fun aFirstExplicitImportSeedsModelsWithOnePublication() = runTest {
        val f = fixture(seed = false) { answer() }
        f.hub.syncComputerModels(importProfiles = true)
        assertEquals(listOf(remote), f.models.state.value.profiles)
        assertTrue(f.models.state.value.initialised)
        assertEquals(1, f.backing.writes)
        assertEquals(ModelSyncStatus.Synced, f.models.state.value.status)
    }
}
