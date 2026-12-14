package jensen.poem

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

/** 默认只允许 HTTPS 和系统 CA;明文例外严格限于本机回环和模拟器宿主。 */
class NetworkSecurityConfigTest {

    private fun baseConfig(): Element {
        val file = File("src/main/res/xml/network_security_config.xml")
        assertTrue("network security config not found from ${File(".").absolutePath}", file.exists())
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file)
        val configs = doc.getElementsByTagName("base-config")
        assertEquals("expected exactly one base-config", 1, configs.length)
        return configs.item(0) as Element
    }

    @Test
    fun cleartextIsDeniedByDefault() {
        assertEquals("false", baseConfig().getAttribute("cleartextTrafficPermitted"))
    }

    @Test
    fun trustAnchorsOnlyIncludeSystemCertificates() {
        val anchors = baseConfig().getElementsByTagName("certificates")
        val sources = (0 until anchors.length).map { (anchors.item(it) as Element).getAttribute("src") }
        assertEquals(listOf("system"), sources)
        assertEquals(1, baseConfig().ownerDocument.getElementsByTagName("certificates").length)
    }

    @Test
    fun cleartextExceptionsOnlyAllowExactLocalHosts() {
        val configs = baseConfig().ownerDocument.getElementsByTagName("domain-config")
        assertEquals(1, configs.length)
        val config = configs.item(0) as Element
        assertEquals("true", config.getAttribute("cleartextTrafficPermitted"))
        val domains = config.getElementsByTagName("domain")
        val hosts = (0 until domains.length).map {
            val domain = domains.item(it) as Element
            assertEquals("false", domain.getAttribute("includeSubdomains"))
            domain.textContent.trim()
        }
        assertEquals(setOf("localhost", "127.0.0.1", "10.0.2.2"), hosts.toSet())
    }
}
