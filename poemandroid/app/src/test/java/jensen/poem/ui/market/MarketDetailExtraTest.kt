package jensen.poem.ui.market

import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MarketDetailExtraTest {
    private fun parse(s: String) = Json.parseToJsonElement(s)

    @Test
    fun screenshotsKeepOnlyHttpsDistinctAndCapped() {
        val urls = (1..20).joinToString(",") { "\"https://x.example/$it.png\"" }
        val e = parse("""{"screenshots":["http://a/1.png","https://a/1.png","https://a/1.png","javascript:x","file:///x",1,$urls]}""")
        val out = screenshotUrls(e)
        assertEquals(MAX_SCREENSHOTS, out.size)
        assertEquals("https://a/1.png", out.first())
        assertEquals(emptyList<String>(), screenshotUrls(parse("""{"screenshots":["http://a/1.png"]}""")))
        assertEquals(emptyList<String>(), screenshotUrls(parse("""{}""")))
    }

    @Test
    fun githubInfoReadsLanguageAndSyncTime() {
        val g = githubInfo(parse("""{"github":{"stars":5,"forks":2,"language":"Kotlin","synced_at":"2026-01-02T03:04:05.000Z"}}"""))!!
        assertEquals(5, g.stars)
        assertEquals(2, g.forks)
        assertEquals("Kotlin", g.language)
        assertEquals("2026-01-02T03:04:05.000Z", g.syncedAt)
    }

    @Test
    fun githubInfoToleratesNullsAndMissing() {
        val g = githubInfo(parse("""{"github":{"stars":null,"language":null,"synced_at":null}}"""))!!
        assertNull(g.stars)
        assertNull(g.language)
        assertNull(g.syncedAt)
        assertNull(githubInfo(parse("""{"github":null}""")))
        assertNull(githubInfo(parse("""{}""")))
    }
}
