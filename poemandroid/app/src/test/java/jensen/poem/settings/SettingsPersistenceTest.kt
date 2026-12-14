package jensen.poem.settings

import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.IOException
import javax.crypto.KeyGenerator

/** Publication failures must not advertise configuration that never reached disk. */
class SettingsPersistenceTest {
    @get:Rule val tmp = TemporaryFolder()
    private val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
    private val cipher = AesGcmKeyCipher { key }

    @Test fun failedAutonomousEnableDoesNotChangeNewOrRunningTasks() {
        val file = tmp.root.resolve("approval.json")
        val store = ApprovalStore(file)
        val control = ApprovalControl(store)
        control.setAutonomous(false)
        val running = control.start()
        val previous = blockPublication(file)
        rejectsPublication { control.setAutonomous(true) }
        assertFalse(store.autonomous.value)
        assertFalse(running.autonomous())
        assertFalse(control.start().autonomous())
        assertPreserved(file, previous)
    }

    @Test fun failedMcpUpdatesDoNotEnableAccessOrChangeListeningPort() {
        val store = McpSettings(tmp.root, cipher)
        store.setEnabled(false)
        val file = tmp.root.resolve("mcp.json")
        val previous = blockPublication(file)
        listOf<() -> Unit>(
            { store.setEnabled(true) },
            { store.setHistoryEnabled(true) },
            { store.setCleartextLan(true) },
            { store.setPort(43210) },
        ).forEach { change ->
            rejectsPublication(change)
            assertFalse(store.enabled.value)
            assertFalse(store.historyEnabled.value)
            assertFalse(store.cleartextLan.value)
            assertEquals(McpSettings.DEFAULT_PORT, store.port)
            assertPreserved(file, previous)
        }
    }

    @Test fun failedEnvironmentSaveKeepsCachedAndObservedValues() {
        val store = EnvVarStore(tmp.root)
        store.set("A", "old")
        val file = tmp.root.resolve("env-vars.json")
        val previous = blockPublication(file)
        rejectsPublication { store.set("A", "new") }
        assertEquals(mapOf("A" to "old"), store.all())
        assertEquals(store.all(), store.changes.value)
        assertPreserved(file, previous)
    }

    @Test fun failedPersonaSaveKeepsTheActivePersonaAndList() {
        val store = PersonaStore(tmp.root)
        val persona = store.create("Existing").getOrThrow()
        val file = tmp.root.resolve("personas.json")
        val previous = blockPublication(file)
        assertTrue(store.create("Unsaved").isFailure)
        assertFalse(store.setActive(null))
        assertEquals(listOf(persona), store.personas.value)
        assertEquals(persona.id, store.activeId.value)
        assertPreserved(file, previous)
    }

    @Test fun failedProxySaveDoesNotReconfigureClients() {
        var changes = 0
        val store = NetProxyStore(tmp.root, cipher) { changes++ }
        store.set("http://127.0.0.1:8080")
        val file = tmp.root.resolve("net-proxy.bin")
        val previous = blockPublication(file)
        rejectsPublication { store.set("http://127.0.0.1:9090") }
        assertEquals("http://127.0.0.1:8080", store.get())
        assertEquals(1, changes)
        assertPreserved(file, previous)
    }

    @Test fun failedMemorySaveKeepsThePreviousSwitches() {
        val file = tmp.root.resolve("memory.json")
        val store = MemorySettings(file)
        store.update { it.copy(autoRemember = false) }
        val before = store.switches.value
        val previous = blockPublication(file)
        rejectsPublication { store.update { it.copy(useMemory = false) } }
        assertEquals(before, store.switches.value)
        assertPreserved(file, previous)
    }

    private fun blockPublication(file: File): ByteArray {
        val previous = file.readBytes()
        check(file.delete())
        check(file.mkdir())
        file.resolve("previous").writeBytes(previous)
        return previous
    }

    private fun rejectsPublication(change: () -> Unit) {
        try { change(); fail("Publication must fail") } catch (_: IOException) { }
    }

    private fun assertPreserved(file: File, previous: ByteArray) {
        assertArrayEquals(previous, file.resolve("previous").readBytes())
        assertFalse(file.parentFile!!.list()!!.any { it.startsWith(".poem-state-") })
    }
}
