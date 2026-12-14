package jensen.poem.computer

import jensen.poem.happy.link.ComputerModelPick
import jensen.poem.happy.link.SyncPayload
import jensen.poem.happy.link.SyncProfile
import jensen.poem.settings.KeyCipher
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/** Model state publication and synthetic persistence failures only. */
class ComputerModelsPublicationTest {
    private val a = SyncProfile("a", name = "Computer", apiKey = "fixture-computer-key",
        model = "model-a", extra = buildJsonObject { put("future", "keep") })
    private val own = SyncProfile("own", name = "Phone", apiKey = "fixture-phone-key")
    private val pick = ComputerModelPick("a", "model-a")

    private class Fixture {
        var disk: String? = null
        var encryptionFailure: Exception? = null
        var publicationFailure: Exception? = null
        var beforeEncrypt: () -> Unit = {}
        var beforeSave: () -> Unit = {}
        val cipher = object : KeyCipher {
            override fun encrypt(plain: ByteArray): ByteArray {
                beforeEncrypt()
                encryptionFailure?.let { throw it }
                return plain.map { (it.toInt() xor 0x55).toByte() }.toByteArray()
            }
            override fun decrypt(data: ByteArray) = data.map { (it.toInt() xor 0x55).toByte() }.toByteArray()
        }
        val store = ComputerModelsStore({ disk }, {
            beforeSave()
            publicationFailure?.let { error -> throw error }
            disk = it
        }, cipher)
        fun reopened() = ComputerModelsStore({ disk }, {}, cipher).state.value
    }

    private fun fixture() = Fixture().apply {
        store.onSynced(SyncPayload(profiles = listOf(a)), 1)
        store.saveProfile(a.copy(name = "Phone edit", apiKey = ""))
        store.saveProfile(own)
        store.select("fixture-account", pick)
    }

    @Test fun failedInitialEncryptionDoesNotPublishAnInitialisedModelTable() {
        val f = Fixture()
        val before = f.store.state.value
        val error = IllegalStateException("fixture encryption failure")
        f.encryptionFailure = error
        assertSame(error, runCatching { f.store.onSynced(SyncPayload(profiles = listOf(a)), 1) }.exceptionOrNull())
        assertEquals(before, f.store.state.value)
        assertNull(f.disk)
        f.encryptionFailure = null
        f.store.onSynced(SyncPayload(profiles = listOf(a)), 2)
        assertEquals(listOf(a), f.store.state.value.profiles)
        assertTrue(f.store.state.value.initialised)
        assertEquals(f.store.state.value.copy(status = ModelSyncStatus.Idle), f.reopened())
    }

    @Test fun failedSyncPublicationKeepsThePriorCacheEditsAndSelection() {
        val f = fixture()
        val before = f.store.state.value
        val disk = f.disk
        val error = IllegalStateException("fixture publication failure")
        f.publicationFailure = error
        val payload = SyncPayload(profiles = listOf(a.copy(name = "New computer value")))
        assertSame(error, runCatching { f.store.onSynced(payload, 2) }.exceptionOrNull())
        assertEquals(before, f.store.state.value)
        assertEquals(disk, f.disk)
        f.publicationFailure = null
        f.store.onSynced(payload, 3)
        assertEquals(payload, f.store.state.value.synced)
        assertEquals(before.profiles, f.store.state.value.profiles)
        assertEquals(before.selections, f.reopened().selections)
    }

    @Test fun failedProfileEncryptionKeepsThePreviousKeyAndUnknownFields() {
        val f = fixture()
        val before = f.store.state.value
        val disk = f.disk
        f.encryptionFailure = IllegalStateException("fixture encryption failure")
        assertNotNull(runCatching { f.store.saveProfile(a.copy(name = "Unsaved", apiKey = "new-fixture-key")) }.exceptionOrNull())
        assertEquals(before, f.store.state.value)
        assertEquals(disk, f.disk)
        f.encryptionFailure = null
        f.store.saveProfile(a.copy(name = "Saved", apiKey = "", extra = null))
        assertEquals(a.apiKey, f.store.state.value.profiles.first().apiKey)
        assertEquals(a.extra, f.reopened().profiles.first().extra)
    }

    @Test fun failedImportDoesNotOverwriteLocalProfilesOrTheirSelection() {
        val f = fixture()
        f.store.onSynced(SyncPayload(profiles = listOf(a.copy(name = "Updated computer"))), 2)
        val before = f.store.state.value
        val disk = f.disk
        f.publicationFailure = IllegalStateException("fixture publication failure")
        assertNotNull(runCatching { f.store.importFromSynced() }.exceptionOrNull())
        assertEquals(before, f.store.state.value)
        assertEquals(disk, f.disk)
        f.publicationFailure = null
        assertEquals(1, f.store.importFromSynced())
        assertEquals("Updated computer", f.store.state.value.profiles.first().name)
        assertEquals(own, f.store.state.value.profiles.last())
        assertEquals(pick, f.reopened().selectionFor("fixture-account"))
    }

    @Test fun failedRemovalKeepsTheProfileAndItsAccountSelection() {
        val f = fixture()
        val before = f.store.state.value
        val disk = f.disk
        f.publicationFailure = IllegalStateException("fixture publication failure")
        assertNotNull(runCatching { f.store.removeProfile("a") }.exceptionOrNull())
        assertEquals(before, f.store.state.value)
        assertEquals(disk, f.disk)
        f.publicationFailure = null
        f.store.removeProfile("a")
        assertNull(f.reopened().selectionFor("fixture-account"))
        assertEquals(listOf(own), f.store.state.value.profiles)
    }

    @Test fun failedSelectionDoesNotPublishAnUnstoredChoice() {
        val f = fixture()
        val before = f.store.state.value
        val disk = f.disk
        f.encryptionFailure = IllegalStateException("fixture encryption failure")
        assertNotNull(runCatching { f.store.select("fixture-account", null) }.exceptionOrNull())
        assertEquals(before, f.store.state.value)
        assertEquals(disk, f.disk)
        f.encryptionFailure = null
        f.store.select("fixture-account", null)
        assertNull(f.reopened().selectionFor("fixture-account"))
    }

    @Test fun observersSeeTheOldStateUntilTheSaveCallbackAcceptsTheWrite() {
        val f = fixture()
        val before = f.store.state.value
        var duringEncryption: ComputerModelsState? = null
        var duringSave: ComputerModelsState? = null
        f.beforeEncrypt = { duringEncryption = f.store.state.value }
        f.beforeSave = { duringSave = f.store.state.value }
        f.store.saveProfile(a.copy(name = "Published after save", apiKey = ""))
        assertEquals(before, duringEncryption)
        assertEquals(before, duringSave)
        assertEquals("Published after save", f.store.state.value.profiles.first().name)
        assertEquals(f.store.state.value.copy(status = ModelSyncStatus.Idle), f.reopened())
    }

    @Test fun statusChangesDoNotPersistTheTransientStatus() {
        val f = fixture()
        val disk = f.disk
        f.store.setStatus(ModelSyncStatus.NoAccount)
        assertEquals(disk, f.disk)
        assertEquals(ModelSyncStatus.NoAccount, f.store.state.value.status)
        assertEquals(ModelSyncStatus.Idle, f.reopened().status)
    }

    @Test fun aStatusChangeDuringPersistenceRemainsTheLastVisibleStatus() {
        val f = fixture()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val statusStarted = CountDownLatch(1)
        val error = AtomicReference<Throwable?>()
        f.beforeSave = {
            entered.countDown()
            check(release.await(5, TimeUnit.SECONDS))
        }
        val writer = Thread {
            try { f.store.onSynced(SyncPayload(profiles = listOf(a)), 2) }
            catch (e: Throwable) { error.set(e) }
        }
        val status = Thread {
            statusStarted.countDown()
            try { f.store.setStatus(ModelSyncStatus.NoAccount) }
            catch (e: Throwable) { error.set(e) }
        }
        writer.start()
        assertTrue(entered.await(5, TimeUnit.SECONDS))
        status.start()
        assertTrue(statusStarted.await(5, TimeUnit.SECONDS))
        release.countDown()
        writer.join(5_000)
        status.join(5_000)
        assertFalse(writer.isAlive)
        assertFalse(status.isAlive)
        assertNull(error.get())
        assertEquals(ModelSyncStatus.NoAccount, f.store.state.value.status)
    }
}
