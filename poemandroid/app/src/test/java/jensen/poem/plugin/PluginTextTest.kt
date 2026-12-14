package jensen.poem.plugin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PluginTextTest {
    private val i18n = mapOf(
        "zh-CN" to PluginText("演示", "简体说明"),
        "en" to PluginText("Demo", "English"),
        "pt" to PluginText(null, "Português"),
    )

    private fun pick(locale: String) = pickPluginText(i18n, locale, "demo", "Original")

    @Test fun exactTagWins() = assertEquals("演示" to "简体说明", pick("zh-CN"))

    @Test fun tagNormalisationAcceptsUnderscoreAndCase() = assertEquals("简体说明", pick("zh_cn").second)

    @Test fun sameLanguageBeatsEnglish() = assertEquals("简体说明", pick("zh-TW").second)

    @Test fun androidScriptTagFallsBackToSameLanguage() = assertEquals("演示" to "简体说明", pick("zh-Hant"))

    @Test fun unknownLanguageFallsBackToEnglish() = assertEquals("Demo" to "English", pick("de-DE"))

    @Test fun missingFieldFallsBackOnlyForThatField() {
        // pt 只写了说明:说明用葡语,名称取英文
        assertEquals("Demo" to "Português", pick("pt-BR"))
    }

    @Test fun noTranslationsKeepsTheOriginal() =
        assertEquals("demo" to "Original", pickPluginText(emptyMap(), "zh-CN", "demo", "Original"))

    @Test fun blankTranslationIsTreatedAsMissing() {
        val blank = mapOf("zh-CN" to PluginText("  ", ""))
        assertEquals("demo" to "Original", pickPluginText(blank, "zh-CN", "demo", "Original"))
    }

    @Test fun nullDescriptionStaysNullWithoutTranslations() =
        assertNull(pickPluginText(emptyMap(), "en", "demo", null).second)

    @Test fun recordComputesDisplayTextFromItsOwnI18n() {
        val r = PluginRecord(id = "a.b", name = "demo", version = "1.0.0", description = "Original", i18n = i18n)
        assertEquals("演示", r.displayName("zh-CN"))
        assertEquals("English", r.displayDescription("ja"))
    }

    @Test fun manifestParsesI18nAndRejectsBadTags() {
        val ok = PluginManifest.parse(
            """{"schema":1,"id":"a.b","name":"demo","version":"1.0.0","i18n":{"zh-CN":{"name":"演示"},"en":{"description":"x"}}}""",
        )
        assertTrue(ok.validate("9.9.9").isEmpty())
        assertEquals("演示", ok.i18n["zh-CN"]?.name)
        val bad = PluginManifest.parse("""{"schema":1,"id":"a.b","name":"demo","version":"1.0.0","i18n":{"../x":{"name":"y"}}}""")
        assertTrue(PluginManifest.ERR_I18N in bad.validate("9.9.9"))
        // 老的、没有 i18n 的 manifest 完全不受影响
        val old = PluginManifest.parse("""{"schema":1,"id":"a.b","name":"demo","version":"1.0.0"}""")
        assertFalse(PluginManifest.ERR_I18N in old.validate("9.9.9"))
        assertTrue(old.i18n.isEmpty())
    }

    @Test fun oldRegistryEntriesWithoutI18nStillLoad() {
        val json = kotlinx.serialization.json.Json { ignoreUnknownKeys = true }
        val r = json.decodeFromString(PluginRecord.serializer(), """{"id":"a.b","name":"demo","version":"1.0.0"}""")
        assertTrue(r.i18n.isEmpty())
        assertEquals("demo", r.displayName("zh-CN"))
    }
}
