package jensen.poem.ui.market

import jensen.poem.plugin.market.MarketErrors
import jensen.poem.plugin.market.MarketException
import jensen.poem.plugin.market.VerifyFailure

/** 界面要显示的一条失败原因:稳定的 [kind] 供测试,[text] 是已翻译文字。 */
data class MarketFailure(val kind: Kind, val text: String) {
    enum class Kind {
        NOT_CONFIGURED, RATE_LIMITED, NOT_FOUND, YANKED, NETWORK, SERVER, INCOMPATIBLE,
        SIGNATURE_MISMATCH, KEY_UNTRUSTED, REVOKED, HASH_MISMATCH, MANIFEST_MISMATCH,
        TOO_LARGE, SIZE_MISMATCH, INVALID_PACKAGE, INSTALL, UNKNOWN,
    }
}

/**
 * 把核心抛出的 [MarketException] 映射成 [MarketFailure]。核心已把 `PluginVerifier` 的失败
 * 包成 `MarketException`,码是 [VerifyFailure] 名字的小写(例如 `unknown_key`)。
 * 未知码一律归为 UNKNOWN,绝不据此放宽校验。
 */
object MarketErrorCopy {
    /** 文案来源抽象,让映射可以在 JVM 测试里用假文字验证。 */
    fun interface Texts {
        fun text(kind: MarketFailure.Kind): String
    }

    fun from(error: Throwable, texts: Texts): MarketFailure {
        val kind = kindOf(error)
        return MarketFailure(kind, texts.text(kind))
    }

    fun kindOf(error: Throwable): MarketFailure.Kind {
        val code = (error as? MarketException)?.code ?: return MarketFailure.Kind.UNKNOWN
        return codeKind(code)
    }

    internal fun codeKind(code: String): MarketFailure.Kind = when (code) {
        MarketErrors.DISABLED -> MarketFailure.Kind.NOT_CONFIGURED
        MarketErrors.RATE_LIMITED -> MarketFailure.Kind.RATE_LIMITED
        MarketErrors.NOT_FOUND -> MarketFailure.Kind.NOT_FOUND
        MarketErrors.YANKED -> MarketFailure.Kind.YANKED
        MarketErrors.NETWORK -> MarketFailure.Kind.NETWORK
        MarketErrors.REVOKED, VerifyFailure.REVOKED.name.lowercase() -> MarketFailure.Kind.REVOKED
        MarketErrors.TOO_LARGE, VerifyFailure.TOO_LARGE.name.lowercase() -> MarketFailure.Kind.TOO_LARGE
        MarketErrors.SIZE_MISMATCH -> MarketFailure.Kind.SIZE_MISMATCH
        MarketErrors.MANIFEST_MISMATCH -> MarketFailure.Kind.MANIFEST_MISMATCH
        MarketErrors.INVALID_PACKAGE -> MarketFailure.Kind.INVALID_PACKAGE
        MarketErrors.INSTALL_FAILED -> MarketFailure.Kind.INSTALL
        MarketErrors.INVALID_RESPONSE, MarketErrors.INVALID_ID, MarketErrors.INVALID_VERSION -> MarketFailure.Kind.SERVER
        MarketErrors.INTERNAL -> MarketFailure.Kind.UNKNOWN
        // 包内 manifest / 安装器的码(PluginErrors、PluginManifest.ERR_*)
        "app_too_old", "permissions_unsupported", "only_skills_supported", "unsupported_kind", "schema_unsupported" ->
            MarketFailure.Kind.INCOMPATIBLE
        "unsafe_path", "missing_manifest", "invalid_manifest", "invalid_skill", "invalid_skill_path",
        "missing_name", "invalid_min_app", "io", "empty" -> MarketFailure.Kind.INVALID_PACKAGE
        // 校验失败(PluginVerifier 的 VerifyFailure 名字小写)
        VerifyFailure.HASH_MISMATCH.name.lowercase() -> MarketFailure.Kind.HASH_MISMATCH
        VerifyFailure.UNKNOWN_KEY.name.lowercase() -> MarketFailure.Kind.KEY_UNTRUSTED
        VerifyFailure.BAD_ALGORITHM.name.lowercase(), VerifyFailure.BAD_SIGNATURE_FORMAT.name.lowercase(),
        VerifyFailure.KEY_MISMATCH.name.lowercase(), VerifyFailure.BAD_SIGNATURE.name.lowercase() -> MarketFailure.Kind.SIGNATURE_MISMATCH
        else -> if (code.startsWith("http_")) MarketFailure.Kind.SERVER else MarketFailure.Kind.UNKNOWN
    }
}

/** 市场地址校验失败的原因。核心 [jensen.poem.plugin.market.MarketConfig] 的报错是中文硬编码字符串,这里按文字对应到资源。 */
enum class MarketUrlProblem { WHITESPACE, QUERY_OR_FRAGMENT, FORMAT, NO_SCHEME, NO_HOST, USERINFO, NOT_HTTPS, UNKNOWN }

object MarketUrlCopy {
    /** 对应 `MarketConfig.normalize` 里的 require/throw 文字。改那边的文字时这里和测试会一起报错。 */
    fun problemOf(error: IllegalArgumentException): MarketUrlProblem = when (error.message) {
        "市场地址不能包含空白字符" -> MarketUrlProblem.WHITESPACE
        "市场地址不能带查询参数或片段" -> MarketUrlProblem.QUERY_OR_FRAGMENT
        "市场地址格式不正确" -> MarketUrlProblem.FORMAT
        "市场地址缺少协议" -> MarketUrlProblem.NO_SCHEME
        "市场地址缺少主机名" -> MarketUrlProblem.NO_HOST
        "市场地址不能包含用户名或密码" -> MarketUrlProblem.USERINFO
        "只允许 https 地址(本机地址除外)", "只允许 https 地址" -> MarketUrlProblem.NOT_HTTPS
        else -> MarketUrlProblem.UNKNOWN
    }
}
