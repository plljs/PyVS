package jensen.poem.core.device.adb

import java.io.File
import java.io.IOException
import javax.crypto.KeyGenerator
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Portable local fixtures only; no Android Keystore or device is accessed. */
class AdbKeyClearTest {
    @get:Rule val tmp = TemporaryFolder()
    private fun key() = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()

    private class Store : AdbKeyStore {
        var bytes: ByteArray? = TestTls.client.keyPair.private.encoded
        var clearFails = false
        var unreadable = false
        var writes = 0
        override fun read(): ByteArray? {
            if (unreadable) throw AdbKeyUnreadableException("fixture unreadable")
            return bytes
        }
        override fun write(pkcs8: ByteArray) { writes++; bytes = pkcs8.copyOf() }
        override fun clear() {
            if (clearFails) throw IOException("fixture deletion denied")
            bytes = null
            unreadable = false
        }
    }

    @Test fun clearingAnAbsentKeyDoesNotCreateDirectoriesOrRequestWrappingKeys() {
        val parent = File(tmp.root, "absent")
        val file = File(parent, "adbkey.bin")
        var requests = 0
        val store = WrappedKeyFile(file) { requests++; key() }
        store.clear()
        store.clear()
        assertFalse(parent.exists())
        assertNull(store.read())
        assertEquals(0, requests)
    }

    @Test fun clearingAKeyRemovesOnlyItsSlotAndPreservesAnExistingRecoveryFile() {
        val file = File(tmp.root, "adbkey.bin")
        val wrapping = key()
        var requests = 0
        val store = WrappedKeyFile(file) { requests++; wrapping }
        store.write(TestTls.client.keyPair.private.encoded)
        val recovery = File(file.path + ".tmp").apply { writeBytes(byteArrayOf(9, 8, 7)) }
        val before = requests
        store.clear()
        assertFalse(file.exists())
        assertNull(store.read())
        assertEquals(before, requests)
        assertArrayEquals(byteArrayOf(9, 8, 7), recovery.readBytes())
    }

    @Test fun aNonemptyDirectorySlotReportsClearFailureWithoutErasingItsContents() {
        val file = tmp.newFolder("adbkey.bin")
        val evidence = File(file, "keep.bin").apply { writeBytes(byteArrayOf(1, 9, 3)) }
        var requests = 0
        val store = WrappedKeyFile(file) { requests++; key() }
        assertThrows(IOException::class.java) { store.clear() }
        assertArrayEquals(byteArrayOf(1, 9, 3), evidence.readBytes())
        assertEquals(0, requests)
    }

    @Test fun clearingAnEmptyDirectorySlotKeepsThePreviousSuccessfulClearBehavior() {
        val file = tmp.newFolder("adbkey.bin")
        WrappedKeyFile(file) { error("Clear must not request a wrapping key") }.clear()
        assertFalse(file.exists())
    }

    @Test fun aFailedForgetInvalidatesTheCacheAndDoesNotLeaveTheOldLoadedState() {
        val store = Store()
        val source = AdbIdentitySource(store, { "poem@fixture" })
        val first = source.forConnect()
        assertEquals(AdbKeyState.Loaded, source.state)
        store.clearFails = true
        assertThrows(IOException::class.java) { source.forget() }
        assertEquals(AdbKeyState.NotLoaded, source.state)
        assertEquals(0, store.writes)
        store.clearFails = false
        val reloaded = source.forConnect()
        assertNotSame(first, reloaded)
        assertEquals(first.adbPublicKey, reloaded.adbPublicKey)
        assertEquals(AdbKeyState.Loaded, source.state)
    }

    @Test fun retryingAFailedForgetCanClearAndCreateANewPairingIdentity() {
        val store = Store()
        val source = AdbIdentitySource(store, { "poem@fixture" })
        val old = source.forConnect()
        store.clearFails = true
        assertThrows(IOException::class.java) { source.forget() }
        store.clearFails = false
        source.forget()
        assertEquals(AdbKeyState.NotLoaded, source.state)
        assertNull(store.bytes)
        val paired = source.forPairing()
        assertNotEquals(old.adbPublicKey, paired.adbPublicKey)
        assertArrayEquals(paired.keyPair.private.encoded, store.bytes)
        assertSame(paired, source.forConnect())
    }

    @Test fun aFailedClearDuringPairingMustNotTryWritingAReplacementKey() {
        val file = tmp.newFolder("adbkey.bin")
        val evidence = File(file, "keep.bin").apply { writeBytes(byteArrayOf(4, 5, 6)) }
        var requests = 0
        val source = AdbIdentitySource(WrappedKeyFile(file) { requests++; key() }, { "poem@fixture" })
        assertThrows(IOException::class.java) { source.forPairing() }
        assertEquals(AdbKeyState.Unreadable, source.state)
        assertEquals("Failed clear must stop before encryption or replacement", 0, requests)
        assertArrayEquals(byteArrayOf(4, 5, 6), evidence.readBytes())
        assertEquals(setOf(file.name), tmp.root.list()!!.toSet())
    }

    @Test fun clearPreservesARecoveryDirectoryAndItsFiles() {
        val file = File(tmp.root, "adbkey.bin")
        val recovery = File(file.path + ".tmp").apply { mkdir() }
        val evidence = File(recovery, "keep.bin").apply { writeBytes(byteArrayOf(7, 8, 9)) }
        val wrapping = key()
        val store = WrappedKeyFile(file) { wrapping }
        store.write(TestTls.client.keyPair.private.encoded)
        store.clear()
        assertArrayEquals(byteArrayOf(7, 8, 9), evidence.readBytes())
        assertEquals(setOf(recovery.name), tmp.root.list()!!.toSet())
    }
}
