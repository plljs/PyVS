package jensen.poem.computer

import jensen.poem.happy.crypto.Base64Variant
import jensen.poem.happy.crypto.encodeBase64
import jensen.poem.happy.link.OkRelayHttp
import jensen.poem.settings.FeatureFlagsCapsuleTest.MemoryPrefs
import jensen.poem.settings.KeyCipher
import jensen.poem.happy.link.RelayAccount
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** OkHttp application interceptors return synthetic responses without proceeding to a socket. */
@OptIn(ExperimentalCoroutinesApi::class)
class RelayTokenRenewalTest {
    private val old = RelayAccount("https://relay.example.invalid",
        encodeBase64(ByteArray(32) { it.toByte() }, Base64Variant.Url), "fixtureOldHeader.fixtureOldPayload.fixtureOldSignature")
    private val renewed = "fixtureNewHeader.fixtureNewPayload.fixtureNewSignature"

    private class Answer(var token: String? = null, var status: Int = 200) : Interceptor {
        var before: () -> Unit = {}
        override fun intercept(chain: Interceptor.Chain): Response {
            assertTrue(chain.request().url.host.endsWith(".example.invalid"))
            before()
            return Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1)
                .code(status).message("Synthetic fixture").body("{}".toResponseBody())
                .apply { token?.let { header("X-Relay-Renewed-Token", it) } }.build()
        }
    }

    private class Gate {
        val entered = CompletableDeferred<Unit>()
        private val release = CountDownLatch(1)
        fun block() {
            entered.complete(Unit)
            check(release.await(10, TimeUnit.SECONDS)) { "Fixture release timed out" }
        }
        fun open() = release.countDown()
    }

    private fun store(account: RelayAccount = old) = ComputerStore(MemoryPrefs(), object : KeyCipher {
        override fun encrypt(plain: ByteArray) = plain.copyOf()
        override fun decrypt(data: ByteArray) = data.copyOf()
    }).apply { saveRelayAccount(account) }

    private fun http(answer: Answer) = OkRelayHttp(OkHttpClient.Builder().addInterceptor(answer).build())

    private fun TestScope.hub(store: ComputerStore, http: OkRelayHttp) =
        ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()), deviceName = "Fixture",
            relayHttp = http, relayDiagnostic = { _, _ -> })

    private suspend fun TestScope.delayed(action: (ComputerStore, ComputerHub) -> Unit): ComputerStore {
        val answer = Answer(renewed)
        val gate = Gate()
        answer.before = gate::block
        val store = store()
        val http = http(answer)
        val hub = hub(store, http)
        val request = async { http.get(old.server, "/fixture", old.token) }
        try {
            gate.entered.await()
            action(store, hub)
        } finally { gate.open() }
        request.await()
        return store
    }

    @Test fun aLateRenewalCannotChangeTheSameTokenOnAnotherServer() = runTest {
        val changed = old.copy(server = "https://other.example.invalid")
        assertEquals(changed, delayed { store, _ -> store.saveRelayAccount(changed) }.relayAccount())
    }

    @Test fun aLateRenewalCannotChangeTheSameTokenWithAnotherMasterKey() = runTest {
        val changed = old.copy(secret = encodeBase64(ByteArray(32) { 7 }, Base64Variant.Url))
        assertEquals(changed, delayed { store, _ -> store.saveRelayAccount(changed) }.relayAccount())
    }

    @Test fun forgettingAndRestoringIdenticalCredentialsInvalidatesPendingRenewal() = runTest {
        assertEquals(old, delayed { store, hub -> hub.forgetRelay(); store.saveRelayAccount(old) }.relayAccount())
    }

    @Test fun rejectingAndRestoringIdenticalCredentialsInvalidatesPendingRenewal() = runTest {
        assertEquals(old, delayed { store, hub -> hub.tokenRejected(); store.saveRelayAccount(old) }.relayAccount())
    }

    @Test fun aRequestForAnotherServerCannotClaimTheCurrentAccount() = runTest {
        val store = store(old.copy(server = "https://other.example.invalid"))
        val http = http(Answer(renewed))
        hub(store, http)
        http.get(old.server, "/fixture", old.token)
        assertEquals(old.token, store.relayAccount()!!.token)
    }

    @Test fun replacingTheHandlerDoesNotTransferAnInflightRenewalToAnotherStore() = runTest {
        val gate = Gate()
        val answer = Answer(renewed).apply { before = gate::block }
        val http = http(answer)
        val first = store(); hub(first, http)
        val request = async { http.get(old.server, "/fixture", old.token) }
        val second = store()
        try { gate.entered.await(); hub(second, http) } finally { gate.open() }
        request.await()
        assertEquals(old, second.relayAccount())
        assertEquals(old.copy(token = renewed), first.relayAccount())
    }

    @Test fun aCancelledRequestCannotPublishALateRenewal() = runTest {
        val gate = Gate()
        val answer = Answer(renewed).apply { before = gate::block }
        val store = store()
        val http = http(answer); hub(store, http)
        val request = launch { http.get(old.server, "/fixture", old.token) }
        try { gate.entered.await(); request.cancel() } finally { gate.open() }
        request.join()
        assertTrue(request.isCancelled)
        assertEquals(old, store.relayAccount())
    }

    @Test fun aCurrentAuthenticatedSuccessRenewsOnlyTheToken() = runTest {
        val store = store()
        val http = http(Answer(renewed)); hub(store, http)
        assertTrue(http.get(old.server, "/fixture", old.token).isEmpty())
        assertEquals(old.copy(token = renewed), store.relayAccount())
    }

    @Test fun anonymousAndFailedResponsesCannotRenewAnAccount() = runTest {
        val store = store()
        val answer = Answer(renewed)
        val http = http(answer); hub(store, http)
        http.get(old.server, "/fixture", null)
        assertEquals(old, store.relayAccount())
        answer.status = 401
        assertTrue(runCatching { http.get(old.server, "/fixture", old.token) }.isFailure)
        assertEquals(old, store.relayAccount())
    }

    @Test fun malformedOrUnchangedRenewalHeadersAreIgnored() = runTest {
        val store = store()
        val answer = Answer()
        val http = http(answer); hub(store, http)
        for (value in listOf("short", "x".repeat(2050) + ".x.x", old.token, "only.one-dot")) {
            answer.token = value
            http.get(old.server, "/fixture", old.token)
            assertEquals(old, store.relayAccount())
        }
    }

    @Test fun competingRenewalsOfOneSnapshotHaveOnlyOneWinner() = runTest {
        val store = store()
        val snapshot = store.captureRelayAccount()!!
        val start = CompletableDeferred<Unit>()
        val tokens = listOf(renewed, "anotherHeader.anotherPayload.anotherSignature")
        val jobs = tokens.map { token -> async(Dispatchers.Default) {
            start.await()
            store.renewRelayToken(snapshot, token)
        } }
        start.complete(Unit)
        val accepted = jobs.awaitAll()
        assertEquals(1, accepted.count { it })
        assertEquals(old.copy(token = tokens[accepted.indexOf(true)]), store.relayAccount())
        assertFalse(store.renewRelayToken(snapshot, old.token))
    }
}
