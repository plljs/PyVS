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

/** Synthetic login responses and memory preferences only. No HTTP transport or real account. */
@OptIn(ExperimentalCoroutinesApi::class)
class RelayLoginOwnershipTest {
    private companion object {
        const val first = "https://first.example.invalid"
        const val second = "https://second.example.invalid"
        const val password = "fixture-password"
        val salt = ByteArray(16) { it.toByte() }
        val master = ByteArray(32) { (it + 3).toByte() }
        val wrapped by lazy { LoginCrypto.wrap(master, LoginCrypto.derive(password, salt, 100_000).wrapKey) }
        val existing = RelayAccount("https://existing.example.invalid", "fixture-master", "existing-token")
    }

    private class Http(val before: suspend (String, String) -> Unit) : RelayHttp {
        val paths = mutableListOf<Pair<String, String>>()
        override suspend fun get(server: String, path: String, token: String?) = error("Unexpected GET")
        override suspend fun post(server: String, path: String, token: String?, body: JsonObject): JsonObject {
            paths += server to path
            before(server, path)
            return when (path) {
                "/v1/login/captcha/verify" -> buildJsonObject { put("ticket", "fixture-ticket") }
                "/v1/login/salt" -> buildJsonObject { put("salt", encodeBase64(salt)); put("iterations", 100_000) }
                "/v1/login/register" -> buildJsonObject { put("token", "registered-token") }
                "/v1/login/login", "/v1/login/2fa" -> buildJsonObject {
                    put("salt", encodeBase64(salt)); put("iterations", 100_000)
                    put("wrappedSecret", wrapped); put("token", "$server-token")
                }
                else -> error("Unexpected path $path")
            }
        }
    }

    private data class Fixture(val store: ComputerStore, val hub: ComputerHub, val http: Http)
    private fun TestScope.fixture(before: suspend (String, String) -> Unit = { _, _ -> }): Fixture {
        val cipher = object : KeyCipher {
            override fun encrypt(plain: ByteArray) = plain.copyOf()
            override fun decrypt(data: ByteArray) = data.copyOf()
        }
        val store = ComputerStore(MemoryPrefs(), cipher)
        val http = Http(before)
        return Fixture(store, ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()),
            deviceName = "Fixture", relayHttp = http), http)
    }

    private suspend fun ComputerHub.login(server: String = first) =
        loginRelay(server, "fixture_user", password, false)

    private class Gate(private val target: String, private val server: String = first) {
        val entered = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        suspend fun before(base: String, path: String) {
            if (base == server && path == target) {
                entered.complete(Unit)
                // Deliberately model a transport that completes despite cancellation.
                withContext(NonCancellable) { release.await() }
            }
        }
    }

    @Test fun currentLoginStillPublishesAccountAndRememberedServer() = runTest {
        val f = fixture()
        assertEquals(first, f.hub.login())
        assertEquals(RelayAccount(first, encodeBase64(master, Base64Variant.Url), "$first-token"), f.hub.account)
        assertEquals(first, f.store.relayServer)
    }

    @Test fun currentRegistrationStillPublishesItsAccount() = runTest {
        val f = fixture()
        assertEquals(first, f.hub.loginRelay(first, "fixture_user", password, true))
        assertEquals("registered-token", f.hub.account?.token)
        assertEquals(first, f.store.relayServer)
    }

    @Test fun currentTwoFactorStillPublishesItsAccount() = runTest {
        val f = fixture()
        assertEquals(first, f.hub.loginTwoFactor(first, password, "fixture-challenge", "123456"))
        assertEquals("$first-token", f.hub.account?.token)
        assertEquals(first, f.store.relayServer)
    }

    @Test fun cancelledLoginCannotPublishALateSuccess() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture(gate::before)
        f.store.relayServer = second
        var published = false
        val job = launch { try { f.hub.login(); published = true } catch (_: CancellationException) {} }
        gate.entered.await()
        job.cancel()
        gate.release.complete(Unit)
        job.join()
        assertFalse(published)
        assertNull(f.hub.account)
        assertEquals(second, f.store.relayServer)
    }

    @Test fun cancelledRegistrationCannotPublishALateSuccess() = runTest {
        val gate = Gate("/v1/login/register")
        val f = fixture(gate::before)
        val job = launch { try { f.hub.loginRelay(first, "fixture_user", password, true) } catch (_: CancellationException) {} }
        gate.entered.await()
        job.cancel()
        gate.release.complete(Unit)
        job.join()
        assertNull(f.hub.account)
        assertNull(f.store.relayServer)
    }

    @Test fun pendingLoginCannotUndoAnExplicitForget() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture(gate::before)
        val request = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        f.hub.forgetRelay()
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertNull(f.hub.account)
        assertEquals(ComputerList.NotPaired, f.hub.list.value)
    }

    @Test fun pendingRegistrationCannotUndoAnExplicitForget() = runTest {
        val gate = Gate("/v1/login/register")
        val f = fixture(gate::before)
        val request = async { runCatching { f.hub.loginRelay(first, "fixture_user", password, true) }.exceptionOrNull() }
        gate.entered.await()
        f.hub.forgetRelay()
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertNull(f.hub.account)
    }

    @Test fun pendingTwoFactorCannotUndoAnExplicitForget() = runTest {
        val gate = Gate("/v1/login/2fa")
        val f = fixture(gate::before)
        val request = async { runCatching { f.hub.loginTwoFactor(first, password, "fixture-challenge", "123456") }.exceptionOrNull() }
        gate.entered.await()
        f.hub.forgetRelay()
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertNull(f.hub.account)
    }

    @Test fun earlierLoginCannotOverwriteALaterSuccessfulLogin() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture(gate::before)
        val earlier = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        f.hub.login(second)
        gate.release.complete(Unit)
        assertTrue(earlier.await() is CancellationException)
        assertEquals(second, f.hub.account?.server)
        assertEquals(second, f.store.relayServer)
    }

    @Test fun newerFailedLoginStillSupersedesTheEarlierAttempt() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture { server, path ->
            gate.before(server, path)
            if (server == second) throw RelayException("fixture wrong password", 401, "invalid_credentials")
        }
        val earlier = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        assertTrue(runCatching { f.hub.login(second) }.exceptionOrNull() is RelayException)
        gate.release.complete(Unit)
        assertTrue(earlier.await() is CancellationException)
        assertNull(f.hub.account)
    }

    @Test fun restoringIdenticalAccountFieldsDoesNotRestoreAnOldLoginAttempt() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture(gate::before)
        f.store.saveRelayAccount(existing)
        val request = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        f.store.clearRelayAccount()
        f.store.saveRelayAccount(existing)
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertEquals(existing, f.hub.account)
    }

    @Test fun ordinaryTokenRenewalDoesNotInvalidateThePendingLogin() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture(gate::before)
        f.store.saveRelayAccount(existing)
        val request = async { f.hub.login() }
        gate.entered.await()
        assertTrue(f.store.renewRelayToken(requireNotNull(f.store.captureRelayAccount()), "renewed-token"))
        gate.release.complete(Unit)
        assertEquals(first, request.await())
        assertEquals(first, f.hub.account?.server)
    }

    @Test fun obsoleteLoginErrorsAreReportedAsCancellation() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture { server, path ->
            gate.before(server, path)
            if (path == "/v1/login/login") throw RelayException("fixture wrong password", 401, "invalid_credentials")
        }
        val request = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        f.store.saveRelayAccount(existing)
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertEquals(existing, f.hub.account)
    }

    @Test fun obsoleteTwoFactorChallengesDoNotReachTheNewLoginPage() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture { server, path ->
            gate.before(server, path)
            if (path == "/v1/login/login") throw RelayException("fixture 2fa", 401, "2fa_required", "old-challenge")
        }
        val request = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        f.hub.forgetRelay()
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertNull(f.hub.account)
    }

    @Test fun supersededSaltResponseCannotStartThePasswordLoginStep() = runTest {
        val gate = Gate("/v1/login/salt")
        val f = fixture(gate::before)
        val request = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        f.store.saveRelayAccount(existing)
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertFalse(f.http.paths.any { it.second == "/v1/login/login" })
        assertEquals(existing, f.hub.account)
    }

    @Test fun supersededCaptchaResponseCannotStartRegistration() = runTest {
        val gate = Gate("/v1/login/captcha/verify")
        val f = fixture(gate::before)
        val request = async { runCatching {
            f.hub.loginRelay(first, "fixture_user", password, true, CaptchaAnswer("fixture-captcha", "1234"))
        }.exceptionOrNull() }
        gate.entered.await()
        f.hub.forgetRelay()
        gate.release.complete(Unit)
        assertTrue(request.await() is CancellationException)
        assertFalse(f.http.paths.any { it.second == "/v1/login/register" })
        assertNull(f.hub.account)
    }

    @Test fun anotherHubUsingTheSameStoreCannotBeOverwrittenByTheOldAttempt() = runTest {
        val gate = Gate("/v1/login/login")
        val f = fixture(gate::before)
        val earlier = async { runCatching { f.hub.login() }.exceptionOrNull() }
        gate.entered.await()
        val other = ComputerHub(f.store, backgroundScope, SideStore(MemoryPrefs()),
            deviceName = "Fixture", relayHttp = f.http)
        other.login(second)
        gate.release.complete(Unit)
        assertTrue(earlier.await() is CancellationException)
        assertEquals(second, f.hub.account?.server)
        assertEquals(second, f.store.relayServer)
    }

    @Test fun cancelledTwoFactorCannotPublishALateSuccess() = runTest {
        val gate = Gate("/v1/login/2fa")
        val f = fixture(gate::before)
        val job = launch { try { f.hub.loginTwoFactor(first, password, "fixture-challenge", "123456") } catch (_: CancellationException) {} }
        gate.entered.await()
        job.cancel()
        gate.release.complete(Unit)
        job.join()
        assertNull(f.hub.account)
        assertNull(f.store.relayServer)
    }

    @Test fun anAlreadyCancelledAttemptDoesNotStartRequestsOrCreateADeviceId() = runTest {
        val f = fixture()
        val job = launch {
            currentCoroutineContext().cancel()
            runCatching { f.hub.login() }
        }
        job.join()
        assertTrue(f.http.paths.isEmpty())
        assertNull(f.store.deviceIdStore.deviceId)
        assertNull(f.hub.account)
    }

    @Test fun aCurrentLocalCredentialWriteFailureIsNotHiddenAsAnObsoleteLogin() = runTest {
        val failure = IllegalStateException("fixture credential encryption failed")
        var failWrites = false
        val store = ComputerStore(MemoryPrefs(), object : KeyCipher {
            override fun encrypt(plain: ByteArray): ByteArray {
                if (failWrites) throw failure
                return plain.copyOf()
            }
            override fun decrypt(data: ByteArray) = data.copyOf()
        })
        store.saveRelayAccount(existing)
        store.relayServer = existing.server
        failWrites = true
        val hub = ComputerHub(store, backgroundScope, SideStore(MemoryPrefs()),
            deviceName = "Fixture", relayHttp = Http { _, _ -> })
        assertSame(failure, runCatching { hub.login() }.exceptionOrNull())
        assertEquals(existing, hub.account)
        assertEquals(existing.server, store.relayServer)
    }
}
