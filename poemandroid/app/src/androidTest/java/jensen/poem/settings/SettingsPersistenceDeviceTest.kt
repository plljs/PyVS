package jensen.poem.settings

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.io.IOException

/** Uses private temporary settings, never the user's active configuration. */
@RunWith(AndroidJUnit4::class)
class SettingsPersistenceDeviceTest {
    private val dir = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir,
        "mika125-settings-${System.nanoTime()}").apply { mkdirs() }

    @After fun cleanUp() { dir.deleteRecursively() }

    @Test fun utf8SnapshotReloadsAndFailedPublicationKeepsObservedState() {
        val store = EnvVarStore(dir)
        store.set("TEST", "中文🙂")
        assertEquals(mapOf("TEST" to "中文🙂"), EnvVarStore(dir).all())
        val file = File(dir, "env-vars.json")
        val previous = file.readBytes()
        assertTrue(file.delete())
        assertTrue(file.mkdir())
        File(file, "previous").writeBytes(previous)
        try { store.set("TEST", "unsaved"); fail("Publication must fail") } catch (_: IOException) { }
        assertEquals(mapOf("TEST" to "中文🙂"), store.all())
        assertEquals(store.all(), store.changes.value)
        assertArrayEquals(previous, File(file, "previous").readBytes())
        assertTrue(dir.list()!!.none { it.startsWith(".poem-state-") })
    }

    @Test fun failedApprovalEnableKeepsRunningAndNewTasksRestricted() {
        val file = File(dir, "approval.json")
        val store = ApprovalStore(file)
        val control = ApprovalControl(store)
        control.setAutonomous(false)
        val running = control.start()
        assertTrue(file.delete())
        assertTrue(file.mkdir())
        File(file, "block").writeText("keep")
        try { control.setAutonomous(true); fail("Publication must fail") } catch (_: IOException) { }
        assertFalse(store.autonomous.value)
        assertFalse(running.autonomous())
        assertFalse(control.start().autonomous())
        assertTrue(dir.list()!!.none { it.startsWith(".poem-state-") })
    }
}
