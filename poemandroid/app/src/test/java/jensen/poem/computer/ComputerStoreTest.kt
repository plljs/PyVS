package jensen.poem.computer

import jensen.poem.happy.link.AgentConnectionCredentials
import jensen.poem.settings.FeatureFlagsCapsuleTest
import jensen.poem.settings.KeyCipher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** 已配对电脑的存储:凭据只以密文落盘,打开的那台和删除后的回退。 */
class ComputerStoreTest {
    /** 可识别的"加密":每个字节取反并加前缀,测试里能证明明文没有落盘,也能证明解不开时返回 null。 */
    private class FlipCipher(var broken: Boolean = false) : KeyCipher {
        override fun encrypt(plain: ByteArray) = "ENC:".toByteArray() + ByteArray(plain.size) { (plain[it].toInt().inv()).toByte() }
        override fun decrypt(data: ByteArray): ByteArray {
            check(!broken) { "key gone" }
            val body = data.copyOfRange(4, data.size)
            return ByteArray(body.size) { (body[it].toInt().inv()).toByte() }
        }
    }

    private fun creds(token: String = "tok-secret-1") = AgentConnectionCredentials("10.0.0.5", 4141, "dev1", token)

    private fun store(cipher: KeyCipher = FlipCipher(), prefs: FeatureFlagsCapsuleTest.MemoryPrefs = FeatureFlagsCapsuleTest.MemoryPrefs()) =
        ComputerStore(prefs, cipher) to prefs

    @Test fun startsEmpty() {
        val (s, _) = store()
        assertEquals(emptyList<Computer>(), s.list())
        assertNull(s.openId)
    }

    @Test fun addKeepsTheComputerAndOpensIt() {
        val (s, _) = store()
        val c = s.add("Work PC", creds(), "c1", now = 100)
        assertEquals(listOf(c), s.list())
        assertEquals("c1", s.openId)
        assertEquals("tok-secret-1", s.credentials("c1")?.deviceToken)
    }

    @Test fun theTokenIsNeverStoredInPlainText() {
        val (s, prefs) = store()
        s.add("Work PC", creds("tok-secret-1"), "c1")
        val everything = prefs.all.values.joinToString("|")
        assertFalse(everything.contains("tok-secret-1"))
        assertFalse(everything.contains("10.0.0.5"))
    }

    @Test fun aBlankNameFallsBack() {
        val (s, _) = store()
        assertEquals("Computer", s.add("  ", creds(), "c1").name)
    }

    @Test fun pairingTheSameIdAgainReplacesItAndDoesNotDuplicate() {
        val (s, _) = store()
        s.add("Old", creds("a"), "c1")
        s.add("New", creds("b"), "c1")
        assertEquals(listOf("New"), s.list().map { it.name })
        assertEquals("b", s.credentials("c1")?.deviceToken)
    }

    @Test fun credentialsAreNullWhenTheKeyIsGone() {
        val cipher = FlipCipher()
        val (s, _) = store(cipher)
        s.add("PC", creds(), "c1")
        cipher.broken = true
        assertNull(s.credentials("c1"))
        assertEquals(1, s.list().size)
    }

    @Test fun unknownIdHasNoCredentials() {
        assertNull(store().first.credentials("nope"))
    }

    @Test fun revokedIsRememberedAndKeepsTheName() {
        val (s, _) = store()
        s.add("PC", creds(), "c1")
        s.markRevoked("c1")
        assertTrue(s.list().single().revoked)
        assertEquals("PC", s.list().single().name)
    }

    @Test fun removingTheOpenOneOpensTheNext() {
        val (s, _) = store()
        s.add("A", creds("a"), "c1")
        s.add("B", creds("b"), "c2")
        assertEquals("c2", s.openId)
        s.remove("c2")
        assertEquals("c1", s.openId)
        assertNull(s.credentials("c2"))
    }

    @Test fun removingTheLastOneLeavesNothingOpen() {
        val (s, _) = store()
        s.add("A", creds(), "c1")
        s.remove("c1")
        assertNull(s.openId)
        assertEquals(emptyList<Computer>(), s.list())
    }

    @Test fun removingAnotherKeepsTheOpenOne() {
        val (s, _) = store()
        s.add("A", creds("a"), "c1")
        s.add("B", creds("b"), "c2")
        s.open("c2")
        s.remove("c1")
        assertEquals("c2", s.openId)
    }

    @Test fun anOpenIdThatNoLongerExistsReadsAsNone() {
        val (s, _) = store()
        s.add("A", creds(), "c1")
        s.open("ghost")
        assertNull(s.openId)
    }

    @Test fun aCorruptListReadsEmptyInsteadOfCrashing() {
        val (s, prefs) = store()
        prefs.edit().putString("computers", "{not json").apply()
        assertEquals(emptyList<Computer>(), s.list())
    }
}
