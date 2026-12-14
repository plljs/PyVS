package jensen.poem.computer

import jensen.poem.happy.link.RelayAccount
import jensen.poem.settings.FeatureFlagsCapsuleTest.MemoryPrefs
import jensen.poem.settings.KeyCipher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

/** Remembered endpoint fixtures only; no requests, sockets or real login. */
class RelayServerPreferenceTest {
    private val plain = object : KeyCipher {
        override fun encrypt(plain: ByteArray) = plain.copyOf()
        override fun decrypt(data: ByteArray) = data.copyOf()
    }

    private fun TestScope.hub(prefs: MemoryPrefs): ComputerHub =
        ComputerHub(ComputerStore(prefs, plain), backgroundScope, SideStore(MemoryPrefs()), deviceName = "Fixture")

    @Test fun aFreshInstallUsesTheHappyDefaultWithoutCreatingPreferenceValues() = runTest {
        val prefs = MemoryPrefs()
        assertEquals(DEFAULT_RELAY_SERVER, hub(prefs).lastServer)
        assertTrue(prefs.all.isEmpty())
    }

    @Test fun blankRememberedValuesUseTheDefaultWithoutRewritingTheStoredValue() = runTest {
        for (blank in listOf("", " \t\n")) {
            val prefs = MemoryPrefs()
            ComputerStore(prefs, plain).relayServer = blank
            assertEquals(DEFAULT_RELAY_SERVER, hub(prefs).lastServer)
            assertEquals(blank, ComputerStore(prefs, plain).relayServer)
        }
    }

    @Test fun customHappyEndpointsArePreservedRegardlessOfTheirPort() = runTest {
        for (port in listOf(80, 443, 27197, 44755)) {
            val value = "https://relay.example.invalid:$port"
            val prefs = MemoryPrefs()
            ComputerStore(prefs, plain).relayServer = value
            assertEquals(value, hub(prefs).lastServer)
        }
    }

    @Test fun aPortLikeSubstringInThePathOrQueryCannotReplaceTheEndpoint() = runTest {
        for (value in listOf("https://relay.example.invalid/prefix:44755",
            "https://relay.example.invalid?route=https://upstream.example.invalid:44755")) {
            val prefs = MemoryPrefs()
            ComputerStore(prefs, plain).relayServer = value
            assertEquals(value, hub(prefs).lastServer)
        }
    }

    @Test fun explicitlySavedCustomEndpointsSurviveReopeningTheHub() = runTest {
        val prefs = MemoryPrefs()
        val value = "https://custom.example.invalid:44755"
        hub(prefs).lastServer = value
        assertEquals(value, ComputerStore(prefs, plain).relayServer)
        assertEquals(value, hub(prefs).lastServer)
    }

    @Test fun clearingTheRememberedEndpointRestoresTheDefault() = runTest {
        val prefs = MemoryPrefs()
        val hub = hub(prefs)
        hub.lastServer = "https://relay.example.invalid:27197"
        hub.lastServer = null
        assertNull(ComputerStore(prefs, plain).relayServer)
        assertEquals(DEFAULT_RELAY_SERVER, hub.lastServer)
    }

    @Test fun readingTheEndpointDoesNotChangeTheEncryptedAccountOrOtherPreferences() = runTest {
        val prefs = MemoryPrefs()
        val store = ComputerStore(prefs, plain)
        val account = RelayAccount("https://relay.example.invalid:27197", "fixture-secret", "fixture-token")
        store.saveRelayAccount(account)
        store.relayServer = account.server
        prefs.edit().putString("unrelated", "custom user content").commit()
        val before = prefs.all.toMap()
        assertEquals(account.server, hub(prefs).lastServer)
        assertEquals(before, prefs.all)
        assertEquals(account, store.relayAccount())
    }

}
