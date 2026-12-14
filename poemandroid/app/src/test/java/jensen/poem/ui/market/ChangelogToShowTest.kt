package jensen.poem.ui.market

import jensen.poem.plugin.market.MarketChangelogEntry
import org.junit.Assert.assertEquals
import org.junit.Test

class ChangelogToShowTest {
    private fun e(v: String) = MarketChangelogEntry(version = v, content = "notes $v")
    private val all = listOf("1.3.0", "1.2.0", "1.1.0", "1.0.0", "0.9.0", "0.8.0", "0.7.0").map(::e)

    @Test fun notInstalledShowsLatestFive() {
        assertEquals(listOf("1.3.0", "1.2.0", "1.1.0", "1.0.0", "0.9.0"), changelogToShow(all, null).map { it.version })
    }

    @Test fun installedOldShowsOnlyNewerEntries() {
        assertEquals(listOf("1.3.0", "1.2.0"), changelogToShow(all, "1.1.0").map { it.version })
    }

    @Test fun upToDateFallsBackToLatestFiveInsteadOfEmpty() {
        assertEquals(5, changelogToShow(all, "1.3.0").size)
        assertEquals("1.3.0", changelogToShow(all, "1.3.0").first().version)
    }

    @Test fun invalidInstalledVersionIsTreatedAsNotInstalled() {
        assertEquals(5, changelogToShow(all, "not-a-version").size)
    }

    @Test fun invalidEntryVersionsNeverHideTheRestAndAreSkippedWhenComparing() {
        val dirty = listOf(e("1.2.0"), e("oops"), e("1.0.0"))
        assertEquals(listOf("1.2.0"), changelogToShow(dirty, "1.0.0").map { it.version })
        assertEquals(3, changelogToShow(dirty, null).size)
    }

    @Test fun newerEntriesAreCappedAtTen() {
        val many = (30 downTo 1).map { e("2.$it.0") }
        assertEquals(10, changelogToShow(many, "1.0.0").size)
    }

    @Test fun emptyListIsEmpty() {
        assertEquals(0, changelogToShow(emptyList(), "1.0.0").size)
    }
}
