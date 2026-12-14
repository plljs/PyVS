package jensen.poem.ui.market

import jensen.poem.plugin.market.MarketConfig
import jensen.poem.plugin.market.MarketErrors
import jensen.poem.plugin.market.MarketException
import jensen.poem.plugin.market.VerifyFailure
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Test

class MarketErrorCopyTest {
    private val texts = MarketErrorCopy.Texts { it.name }

    private fun kindOfCode(code: String) = MarketErrorCopy.kindOf(MarketException(code, "x"))

    @Test
    fun everyVerifyFailureHasAKnownKind() {
        // 核心把 VerifyFailure 包成 MarketException,码是枚举名的小写;每一个都必须有明确类别,不能落到 UNKNOWN
        for (f in VerifyFailure.values()) {
            assertNotEquals("VerifyFailure.${f.name}", MarketFailure.Kind.UNKNOWN, kindOfCode(f.name.lowercase()))
        }
    }

    @Test
    fun verificationCodesMapToSpecificMessages() {
        assertEquals(MarketFailure.Kind.HASH_MISMATCH, kindOfCode("hash_mismatch"))
        assertEquals(MarketFailure.Kind.KEY_UNTRUSTED, kindOfCode("unknown_key"))
        assertEquals(MarketFailure.Kind.SIGNATURE_MISMATCH, kindOfCode("bad_signature"))
        assertEquals(MarketFailure.Kind.SIGNATURE_MISMATCH, kindOfCode("key_mismatch"))
        assertEquals(MarketFailure.Kind.SIGNATURE_MISMATCH, kindOfCode("bad_signature_format"))
        assertEquals(MarketFailure.Kind.SIGNATURE_MISMATCH, kindOfCode("bad_algorithm"))
        assertEquals(MarketFailure.Kind.REVOKED, kindOfCode("revoked"))
        assertEquals(MarketFailure.Kind.TOO_LARGE, kindOfCode("too_large"))
        assertEquals(MarketFailure.Kind.INVALID_PACKAGE, kindOfCode("empty"))
        assertEquals(MarketFailure.Kind.INVALID_PACKAGE, kindOfCode("io"))
    }

    @Test
    fun marketErrorCodesMapToKinds() {
        assertEquals(MarketFailure.Kind.RATE_LIMITED, kindOfCode("rate_limited"))
        assertEquals(MarketFailure.Kind.NOT_FOUND, kindOfCode(MarketErrors.NOT_FOUND))
        assertEquals(MarketFailure.Kind.RATE_LIMITED, kindOfCode(MarketErrors.RATE_LIMITED))
        assertEquals(MarketFailure.Kind.YANKED, kindOfCode(MarketErrors.YANKED))
        assertEquals(MarketFailure.Kind.NETWORK, kindOfCode(MarketErrors.NETWORK))
        assertEquals(MarketFailure.Kind.REVOKED, kindOfCode(MarketErrors.REVOKED))
        assertEquals(MarketFailure.Kind.SIZE_MISMATCH, kindOfCode(MarketErrors.SIZE_MISMATCH))
        assertEquals(MarketFailure.Kind.MANIFEST_MISMATCH, kindOfCode(MarketErrors.MANIFEST_MISMATCH))
        assertEquals(MarketFailure.Kind.INSTALL, kindOfCode(MarketErrors.INSTALL_FAILED))
        assertEquals(MarketFailure.Kind.NOT_CONFIGURED, kindOfCode(MarketErrors.DISABLED))
        assertEquals(MarketFailure.Kind.SERVER, kindOfCode("http_500"))
        assertEquals(MarketFailure.Kind.SERVER, kindOfCode(MarketErrors.INVALID_RESPONSE))
    }

    @Test
    fun installerAndManifestCodesMapToPackageOrCompatibility() {
        for (code in listOf("unsafe_path", "missing_manifest", "invalid_manifest", "invalid_skill", "invalid_skill_path")) {
            assertEquals(code, MarketFailure.Kind.INVALID_PACKAGE, kindOfCode(code))
        }
        for (code in listOf("app_too_old", "permissions_unsupported", "only_skills_supported", "unsupported_kind")) {
            assertEquals(code, MarketFailure.Kind.INCOMPATIBLE, kindOfCode(code))
        }
    }

    @Test
    fun unknownCodesNeverPassThrough() {
        // 未知码一律是 UNKNOWN(不放宽、不当成功)
        assertEquals(MarketFailure.Kind.UNKNOWN, kindOfCode("something_new"))
        assertEquals(MarketFailure.Kind.UNKNOWN, MarketErrorCopy.kindOf(IllegalStateException("boom")))
    }

    @Test
    fun fromUsesTheTextsForTheKind() {
        val f = MarketErrorCopy.from(MarketException("unknown_key", "x"), texts)
        assertEquals(MarketFailure.Kind.KEY_UNTRUSTED, f.kind)
        assertEquals("KEY_UNTRUSTED", f.text)
    }

    @Test
    fun everyUrlRejectionReasonIsRecognised() {
        // 用核心真正抛出的错误测,保证文字对不上时这里会失败
        val samples = listOf(
            "https://a b.com",
            "https://x.com?q=1",
            "https://x.com#frag",
            "https://",
            "https://user:pw@x.com",
            "http://example.com",
            "ftp://x.com",
        )
        for (s in samples) {
            val e = runCatching { MarketConfig.normalize(s) }.exceptionOrNull()
            assertNotNull("expected $s to be rejected", e)
            assertNotEquals("unrecognised rejection for $s: ${e!!.message}", MarketUrlProblem.UNKNOWN, MarketUrlCopy.problemOf(e as IllegalArgumentException))
        }
    }

    @Test
    fun urlProblemsMapToTheRightReason() {
        fun problem(s: String) = MarketUrlCopy.problemOf(runCatching { MarketConfig.normalize(s) }.exceptionOrNull() as IllegalArgumentException)
        assertEquals(MarketUrlProblem.NOT_HTTPS, problem("http://example.com"))
        assertEquals(MarketUrlProblem.QUERY_OR_FRAGMENT, problem("https://x.com?q=1"))
        assertEquals(MarketUrlProblem.USERINFO, problem("https://user:pw@x.com"))
        assertEquals(MarketUrlProblem.WHITESPACE, problem("https://a b.com"))
    }
}
