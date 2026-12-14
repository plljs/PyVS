package jensen.poem.settings

import jensen.poem.core.model.Capabilities
import jensen.poem.core.model.ListedModel
import jensen.poem.core.model.ModelRole
import jensen.poem.happy.link.SyncProfile
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import javax.crypto.KeyGenerator

class ComputerImportTest {
    @get:Rule val tmp = TemporaryFolder()
    private val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
    private val caps = Capabilities(toolCalls = true, vision = false, contextTokens = 64_000, reasoning = false)

    private fun store() = ProviderStore(tmp.root, AesGcmKeyCipher { key }, modelFactory = { _, _, _, _ -> error("not used") })

    private fun profile(id: String, name: String, url: String, kind: String = "openai-compat", apiKey: String = "sk-fake-$id", model: String = "m1", models: List<String> = listOf("m1", "m2")) =
        SyncProfile(id, name, kind, url, apiKey, model, models)

    @Test fun mapsKinds() {
        assertEquals(ProviderConfig.Kind.OpenAiCompat, ComputerImport.kindOf("openai-compat"))
        assertEquals(ProviderConfig.Kind.Anthropic, ComputerImport.kindOf("anthropic"))
        assertEquals(ProviderConfig.Kind.Gemini, ComputerImport.kindOf("gemini"))
        assertEquals(ProviderConfig.Kind.OpenAiResponses, ComputerImport.kindOf("openai-responses"))
        assertEquals(ProviderConfig.Kind.OpenAiCompat, ComputerImport.kindOf("something-new"))
    }

    @Test fun importsCopiesKeyUrlModelsAndKeepsProvidersApart() {
        val s = store()
        val r = ComputerImport.import(s, listOf(
            profile("a", "Alpha", "https://a.test/v1"),
            profile("b", "Beta", "https://b.test/v1", kind = "anthropic", models = listOf("c1")),
        ), activeId = "b")
        assertEquals(2, r.added)
        assertEquals(2, s.providers.value.size)
        val a = s.providers.value.first { it.name == "Alpha" }
        val b = s.providers.value.first { it.name == "Beta" }
        assertEquals("sk-fake-a", s.providerKey(a.id))
        assertEquals("sk-fake-b", s.providerKey(b.id))
        assertEquals(ProviderConfig.Kind.Anthropic, b.kind)
        assertEquals(listOf("m1", "m2"), a.models!!.map { it.id })
        assertEquals(setOf("c1", "m1"), b.models!!.map { it.id }.toSet())
        // 主模型还没选:用电脑激活的那家
        assertEquals("Beta", s.provider(s.configFor(ModelRole.Main)!!.providerId)!!.name)
    }

    @Test fun secondImportUpdatesInsteadOfDuplicating() {
        val s = store()
        ComputerImport.import(s, listOf(profile("a", "Alpha", "https://a.test/v1/")))
        val r = ComputerImport.import(s, listOf(profile("a", "Alpha", "https://a.test/v1", apiKey = "sk-fake-new", models = listOf("m1", "m3"))))
        assertEquals(0, r.added)
        assertEquals(1, r.updated)
        val p = s.providers.value.single()
        assertEquals("sk-fake-new", s.providerKey(p.id))
        assertTrue(p.models!!.any { it.id == "m3" })
    }

    @Test fun emptyKeyDoesNotWipeLocalKeyAndMissingUrlIsSkipped() {
        val s = store()
        ComputerImport.import(s, listOf(profile("a", "Alpha", "https://a.test/v1")))
        val r = ComputerImport.import(s, listOf(profile("a", "Alpha", "https://a.test/v1", apiKey = ""), profile("x", "NoUrl", "")))
        assertEquals(1, r.skipped)
        assertEquals("sk-fake-a", s.providerKey(s.providers.value.single().id))
    }

    @Test fun secondProviderDoesNotOverwriteFirstAndRolesMayUseDifferentProviders() {
        val s = store()
        val a = s.connect("Alpha", ProviderConfig.Kind.OpenAiCompat, "https://a.test/v1", "sk-fake-a", listOf(ListedModel("m1")))
        val b = s.connect("Beta", ProviderConfig.Kind.OpenAiCompat, "https://b.test/v1", "sk-fake-b", listOf(ListedModel("n1")))
        assertEquals(2, s.providers.value.size)
        assertTrue(s.use(ModelRole.Main, a.id, "m1", caps))
        assertTrue(s.use(ModelRole.Vision, b.id, "n1", caps))
        assertEquals("Alpha", s.provider(s.configFor(ModelRole.Main)!!.providerId)!!.name)
        assertEquals("Beta", s.provider(s.configFor(ModelRole.Vision)!!.providerId)!!.name)
        assertTrue(s.use(ModelRole.Main, b.id, "n1", caps))
        assertEquals("sk-fake-a", s.providerKey(a.id))
        assertNotNull(s.provider(a.id))
        s.removeProvider(b.id)
        assertEquals(listOf("Alpha"), s.providers.value.map { it.name })
        assertNull(s.roles.value.main)
    }
}
