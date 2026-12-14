package jensen.poem.task

import org.junit.Assert.*
import org.junit.Test
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class ExternalScheduleIdentityTest {
    @Test fun everyManifestScheduleActionIsHandledByTheReceiver() {
        val document = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }
            .newDocumentBuilder().parse(File("src/main/AndroidManifest.xml"))
        val android = "http://schemas.android.com/apk/res/android"
        val receivers = document.getElementsByTagName("receiver")
        val receiver = (0 until receivers.length).map { receivers.item(it) as org.w3c.dom.Element }
            .single { it.getAttributeNS(android, "name") == ExternalScheduleReceiver::class.java.name }
        val actions = receiver.getElementsByTagName("action")
        val declared = (0 until actions.length).map {
            (actions.item(it) as org.w3c.dom.Element).getAttributeNS(android, "name")
        }.toSet()
        assertEquals(setOf("jensen.poem.SCHEDULE"), declared)
        assertEquals("Every advertised entry point must reach the same gated schedule handler",
            declared, setOf(ExternalSchedule.ACTION))
        assertEquals("jensen.poem.SCHEDULE", ExternalSchedule.ACTION)
    }
}
