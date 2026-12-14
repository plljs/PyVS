package jensen.poem.computer

import jensen.poem.happy.link.ComputerModelPick
import jensen.poem.happy.link.SyncPayload
import jensen.poem.happy.link.SyncProfile
import jensen.poem.settings.KeyCipher
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ComputerModelsStoreTest {
    @Test fun officialCredentialsAreExcludedFromCacheAndSelectableProfiles() {
        val store = ComputerModelsStore.inMemory()
        val api = SyncProfile("api", apiKey = "fake-api")
        val official = SyncProfile("official", kind = "chatgpt", apiKey = "fake-login-token")
        store.onSynced(SyncPayload(activeProfileId = "official", profiles = listOf(api, official)), 1)
        assertEquals(listOf(api), store.state.value.profiles)
        assertEquals(listOf(api), store.state.value.synced!!.profiles)
        assertNull(store.state.value.synced!!.activeProfileId)
        store.importFromSynced()
        assertEquals(listOf(api), store.state.value.profiles)
    }
    private class Rot : KeyCipher {
        override fun encrypt(plain: ByteArray) = ByteArray(plain.size) { (plain[it] + 1).toByte() }
        override fun decrypt(data: ByteArray) = ByteArray(data.size) { (data[it] - 1).toByte() }
    }

    private var disk: String? = null
    private fun store() = ComputerModelsStore({ disk }, { disk = it }, Rot())

    private val extra = buildJsonObject { put("temperature", 0.3); put("future_field", "keep") }
    private fun p(id: String, key: String = "sk-fake-$id", extra: JsonObject? = null) =
        SyncProfile(id, "N$id", "openai-compat", "https://$id.test/v1", key, "m", listOf("m"), extra)

    @Test fun persistsEncryptedAndKeepsUnknownExtra() {
        val s = store()
        s.onSynced(SyncPayload(device = "PC", activeProfileId = "a", profiles = listOf(p("a", extra = extra))), 5)
        assertFalse(disk!!.contains("sk-fake"))
        assertFalse(java.util.Base64.getDecoder().decode(disk!!).decodeToString().contains("sk-fake"))
        val again = store().state.value
        assertEquals(extra, again.profiles.single().extra)
        assertEquals("sk-fake-a", again.profiles.single().apiKey)
    }

    @Test fun laterSyncDoesNotOverwritePhoneEditsUntilImport() {
        val s = store()
        s.onSynced(SyncPayload(profiles = listOf(p("a", extra = extra))), 1)
        s.saveProfile(p("a", key = "").copy(name = "Edited", baseUrl = "https://mine/v1"))
        s.saveProfile(p("own"))
        s.onSynced(SyncPayload(profiles = listOf(p("a", key = "sk-fake-new"), p("b"))), 2)
        assertEquals(listOf("a", "own"), s.state.value.profiles.map { it.id })
        assertEquals("Edited", s.state.value.profiles.first().name)
        assertEquals("sk-fake-a", s.state.value.profiles.first().apiKey)
        assertEquals(extra, s.state.value.profiles.first().extra)
        assertEquals(2, s.state.value.synced!!.profiles.size)
        s.importFromSynced()
        assertEquals(setOf("a", "b", "own"), s.state.value.profiles.map { it.id }.toSet())
        assertEquals("sk-fake-new", s.state.value.profiles.first { it.id == "a" }.apiKey)
    }

    @Test fun selectionIsPerAccountAndDroppedWithItsProfile() {
        val s = store()
        s.onSynced(SyncPayload(profiles = listOf(p("a"), p("b"))), 1)
        s.select("acc1", ComputerModelPick("a", "m"))
        assertEquals("a", s.state.value.selectionFor("acc1")!!.profileId)
        assertNull(s.state.value.selectionFor("acc2"))
        s.removeProfile("a")
        assertNull(s.state.value.selectionFor("acc1"))
        assertTrue(store().state.value.selections.isEmpty())
    }
}
