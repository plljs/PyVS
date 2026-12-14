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

/** Synthetic accounts and injected responses only; no sockets or live account operations. */
@OptIn(ExperimentalCoroutinesApi::class)
class RelayAccountOwnershipTest {
    private val master = ByteArray(32) { it.toByte() }
    private val original = RelayAccount(
        "https://account.example.invalid", encodeBase64(master, Base64Variant.Url), "fixture-original-token",
    )
    private val renewed = original.copy(token = "fixture-renewed-token")
    private val other = original.copy(server = "https://other.example.invalid")

    private class Http(
        val read: suspend () -> JsonObject = { error("Unexpected fixture GET") },
        val write: suspend (String) -> JsonObject = { error("Unexpected fixture POST: $it") },
    ) : RelayHttp {
        override suspend fun get(server: String, path: String, token: String?) = read()
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject) = write(path)
    }

    private fun TestScope.fixture(http: RelayHttp): Pair<ComputerStore, ComputerHub> {
        val store = ComputerStore(MemoryPrefs(), object : KeyCipher {
            override fun encrypt(plain: ByteArray) = plain.copyOf()
            override fun decrypt(data: ByteArray) = data.copyOf()
        }).apply { saveRelayAccount(original) }
        return store to ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()),
            deviceName = "Fixture", relayHttp = http, relayDiagnostic = { _, _ -> })
    }

    private fun profile() = buildJsonObject { put("username", "fixture-user") }

    private suspend fun TestScope.rejectedAfterRestore(rejectFirst: Boolean) {
        val response = CompletableDeferred<Unit>()
        val (store, hub) = fixture(Http(read = { response.await(); throw RelayException("fixture rejection", 401) }))
        val request = async { runCatching { hub.accountCall { it.me() } } }
        runCurrent()
        if (rejectFirst) hub.tokenRejected() else hub.forgetRelay()
        store.saveRelayAccount(original)
        val state = hub.list.value
        response.complete(Unit)
        assertTrue(request.await().exceptionOrNull() is CancellationException)
        assertEquals(original, hub.account)
        assertEquals(state, hub.list.value)
    }

    @Test fun staleRejectionCannotClearIdenticalCredentialsAfterForget() = runTest { rejectedAfterRestore(false) }
    @Test fun staleRejectionCannotClearIdenticalCredentialsAfterRejection() = runTest { rejectedAfterRestore(true) }

    @Test fun staleProfileCannotReachThePageAfterIdenticalCredentialsAreRestored() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, hub) = fixture(Http(read = { response.await() }))
        val request = async { runCatching { hub.accountCall { it.me() } } }
        runCurrent()
        hub.forgetRelay()
        store.saveRelayAccount(original)
        response.complete(profile())
        assertTrue(request.await().exceptionOrNull() is CancellationException)
        assertEquals(original, hub.account)
    }

    @Test fun staleProfileCannotReachThePageAfterAnotherLogin() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, hub) = fixture(Http(read = { response.await() }))
        val request = async { runCatching { hub.accountCall { it.me() } } }
        runCurrent()
        store.saveRelayAccount(other)
        response.complete(profile())
        assertTrue(request.await().exceptionOrNull() is CancellationException)
        assertEquals(other, hub.account)
    }

    @Test fun staleFailureCannotReachThePageAfterAnotherLogin() = runTest {
        val response = CompletableDeferred<Unit>()
        val (store, hub) = fixture(Http(read = { response.await(); throw java.io.IOException("fixture offline") }))
        val request = async { runCatching { hub.accountCall { it.me() } } }
        runCurrent()
        store.saveRelayAccount(other)
        response.complete(Unit)
        assertTrue(request.await().exceptionOrNull() is CancellationException)
        assertEquals(other, hub.account)
    }

    @Test fun rejectedOlderTokenCannotSendThePageBackToLoginAfterRenewal() = runTest {
        val response = CompletableDeferred<Unit>()
        val (store, hub) = fixture(Http(read = { response.await(); throw RelayException("fixture old token", 401) }))
        val request = async { runCatching { hub.accountCall { it.me() } } }
        runCurrent()
        assertTrue(store.renewRelayToken(store.captureRelayAccount()!!, renewed.token))
        response.complete(Unit)
        assertTrue(request.await().exceptionOrNull() is CancellationException)
        assertEquals(renewed, hub.account)
    }

    @Test fun cancelledRejectionCannotClearCurrentCredentials() = runTest {
        val response = CompletableDeferred<Unit>()
        val (_, hub) = fixture(Http(read = { withContext(NonCancellable) {
            response.await()
            throw RelayException("fixture late rejection", 401)
        } }))
        val request = launch { runCatching { hub.accountCall { it.me() } } }
        runCurrent()
        request.cancel()
        response.complete(Unit)
        request.join()
        assertEquals(original, hub.account)
        assertNotEquals(ComputerList.Revoked, hub.list.value)
    }

    @Test fun currentRejectionStillClearsCredentialsAndReportsTheError() = runTest {
        val (_, hub) = fixture(Http(read = { throw RelayException("fixture current rejection", 401) }))
        assertTrue(runCatching { hub.accountCall { it.me() } }.exceptionOrNull() is RelayException)
        assertNull(hub.account)
        assertEquals(ComputerList.Revoked, hub.list.value)
    }

    @Test fun currentProfileStillReturnsAfterOrdinaryTokenRenewal() = runTest {
        val response = CompletableDeferred<JsonObject>()
        val (store, hub) = fixture(Http(read = { response.await() }))
        val request = async { hub.accountCall { it.me() } }
        runCurrent()
        assertTrue(store.renewRelayToken(store.captureRelayAccount()!!, renewed.token))
        response.complete(profile())
        assertEquals("fixture-user", request.await().username)
        assertEquals(renewed, hub.account)
    }

    private suspend fun TestScope.passwordResponse(
        change: (ComputerStore, ComputerHub) -> Unit,
    ): Triple<Result<Unit>, ComputerHub, ComputerList> {
        val salt = ByteArray(16) { 3 }
        val keys = LoginCrypto.derive("fixture-old-password", salt, 100_000)
        val ready = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val (store, hub) = fixture(Http(write = { path -> when (path) {
            "/v1/login/salt" -> buildJsonObject { put("salt", encodeBase64(salt)); put("iterations", 100_000) }
            "/v1/login/secret" -> buildJsonObject {
                put("salt", encodeBase64(salt)); put("iterations", 100_000)
                put("wrappedSecret", LoginCrypto.wrap(master, keys.wrapKey))
            }
            "/v1/login/password" -> {
                ready.complete(Unit)
                release.await()
                buildJsonObject { put("token", "fixture-password-token") }
            }
            else -> error("Unexpected fixture path: $path")
        } }))
        val request = async { runCatching { hub.changePassword("fixture-user", "fixture-old-password", "fixture-new-password") } }
        ready.await()
        change(store, hub)
        val state = hub.list.value
        release.complete(Unit)
        return Triple(request.await(), hub, state)
    }

    @Test fun stalePasswordResponseCannotReplaceIdenticalRestoredCredentials() = runTest {
        val (result, hub, state) = passwordResponse { store, hub -> hub.forgetRelay(); store.saveRelayAccount(original) }
        assertTrue(result.exceptionOrNull() is CancellationException)
        assertEquals(original, hub.account)
        assertEquals(state, hub.list.value)
    }

    @Test fun stalePasswordResponseCannotReplaceANewerLoginWithTheSameMasterKey() = runTest {
        val (result, hub, _) = passwordResponse { store, _ -> store.saveRelayAccount(renewed) }
        assertTrue(result.exceptionOrNull() is CancellationException)
        assertEquals(renewed, hub.account)
    }

    @Test fun currentPasswordResponseStillPublishesAfterOrdinaryTokenRenewal() = runTest {
        val (result, hub, _) = passwordResponse { store, _ ->
            assertTrue(store.renewRelayToken(store.captureRelayAccount()!!, renewed.token))
        }
        assertTrue(result.isSuccess)
        assertEquals(original.copy(token = "fixture-password-token"), hub.account)
    }

    @Test fun renewalKeepsAccountOwnershipButInvalidatesOldRejectionAndRenewalSnapshots() = runTest {
        val (store, _) = fixture(Http())
        val snapshot = store.captureRelayAccount()!!
        assertTrue(store.renewRelayToken(snapshot, renewed.token))
        assertTrue(store.ownsRelayAccount(snapshot))
        assertFalse(store.clearRelayAccountIfCurrent(snapshot))
        assertFalse(store.renewRelayToken(snapshot, original.token))
        assertEquals(renewed, store.relayAccount())
    }

    @Test fun identicalAccountSaveStartsANewLifetimeAndCannotBeClearedByAnOldSnapshot() = runTest {
        val (store, _) = fixture(Http())
        val snapshot = store.captureRelayAccount()!!
        store.saveRelayAccount(original)
        assertFalse(store.ownsRelayAccount(snapshot))
        assertFalse(store.clearRelayAccountIfCurrent(snapshot))
        assertFalse(store.completeRelayPasswordChange(snapshot, "fixture-password-token"))
        assertEquals(original, store.relayAccount())
    }

    @Test fun passwordCompletionInvalidatesEarlierRequestsAndPendingRenewal() = runTest {
        val (store, _) = fixture(Http())
        val snapshot = store.captureRelayAccount()!!
        assertTrue(store.completeRelayPasswordChange(snapshot, "fixture-password-token"))
        assertFalse(store.ownsRelayAccount(snapshot))
        assertFalse(store.clearRelayAccountIfCurrent(snapshot))
        assertFalse(store.renewRelayToken(snapshot, renewed.token))
        assertEquals(original.copy(token = "fixture-password-token"), store.relayAccount())
    }

    @Test fun concurrentPasswordCompletionsOfOneLifetimeHaveOneWinner() = runTest {
        val (store, _) = fixture(Http())
        val snapshot = store.captureRelayAccount()!!
        val results = listOf("fixture-password-a", "fixture-password-b").map { token ->
            async(Dispatchers.Default) { token to store.completeRelayPasswordChange(snapshot, token) }
        }.awaitAll()
        assertEquals(1, results.count { it.second })
        assertEquals(results.single { it.second }.first, store.relayAccount()!!.token)
    }

    @Test fun obsoleteAccountBlockCannotStartItsNextRequest() = runTest {
        val response = CompletableDeferred<JsonObject>()
        var calls = 0
        val (store, hub) = fixture(Http(read = {
            calls++
            if (calls == 1) response.await() else JsonObject(emptyMap())
        }))
        val request = async { runCatching { hub.accountCall { it.me(); it.devices() } } }
        runCurrent()
        store.saveRelayAccount(other)
        response.complete(profile())
        assertTrue(request.await().exceptionOrNull() is CancellationException)
        assertEquals(1, calls)
    }

    @Test fun passwordFlowCannotSubmitTheNextStepAfterIdenticalCredentialsAreRestored() = runTest {
        val saltResponse = CompletableDeferred<JsonObject>()
        val paths = mutableListOf<String>()
        val (store, hub) = fixture(Http(write = { path ->
            paths += path
            if (path == "/v1/login/salt") saltResponse.await() else throw RelayException("obsolete step reached", 500)
        }))
        val request = async { runCatching { hub.changePassword("fixture-user", "fixture-old-password", "fixture-new-password") } }
        runCurrent()
        hub.forgetRelay()
        store.saveRelayAccount(original)
        saltResponse.complete(buildJsonObject { put("salt", encodeBase64(ByteArray(16) { 3 })); put("iterations", 100_000) })
        assertTrue(request.await().exceptionOrNull() is CancellationException)
        assertEquals(listOf("/v1/login/salt"), paths)
        assertEquals(original, hub.account)
    }
}
