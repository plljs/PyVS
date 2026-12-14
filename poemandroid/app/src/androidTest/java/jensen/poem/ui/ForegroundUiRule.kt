package jensen.poem.ui

import androidx.test.platform.app.InstrumentationRegistry
import java.io.FileInputStream
import org.junit.rules.ExternalResource

/** Start UI tests from the foreground, including on devices that block background activity starts. */
class ForegroundUiRule : ExternalResource() {
    override fun before() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val component = "${instrumentation.targetContext.packageName}/${MainActivity::class.java.name}"
        // The shell initiates a normal foreground launch; no app-op or system permission is changed.
        val output = instrumentation.uiAutomation.executeShellCommand("am start -W -n $component").use { descriptor ->
            FileInputStream(descriptor.fileDescriptor).bufferedReader().use { it.readText() }
        }
        check(!output.contains("Error:")) { "Could not foreground the test application: $output" }
        instrumentation.waitForIdleSync()
    }
}
