package jensen.poem.ui.market

import jensen.poem.R
import jensen.poem.i18n.tr

/** 把错误类别映射到界面文字(生产环境用 strings_market.xml)。 */
object MarketTexts : MarketErrorCopy.Texts {
    override fun text(kind: MarketFailure.Kind): String = tr(
        when (kind) {
            MarketFailure.Kind.NOT_CONFIGURED -> R.string.market_error_not_configured
            MarketFailure.Kind.RATE_LIMITED -> R.string.market_error_rate_limited
            MarketFailure.Kind.NOT_FOUND -> R.string.market_error_not_found
            MarketFailure.Kind.YANKED -> R.string.market_error_yanked
            MarketFailure.Kind.NETWORK -> R.string.market_error_network
            MarketFailure.Kind.SERVER -> R.string.market_error_server
            MarketFailure.Kind.INCOMPATIBLE -> R.string.market_error_incompatible
            MarketFailure.Kind.SIGNATURE_MISMATCH -> R.string.market_error_signature
            MarketFailure.Kind.KEY_UNTRUSTED -> R.string.market_error_key_untrusted
            MarketFailure.Kind.REVOKED -> R.string.market_error_revoked
            MarketFailure.Kind.HASH_MISMATCH -> R.string.market_error_hash
            MarketFailure.Kind.MANIFEST_MISMATCH -> R.string.market_error_manifest
            MarketFailure.Kind.TOO_LARGE -> R.string.market_error_too_large
            MarketFailure.Kind.SIZE_MISMATCH -> R.string.market_error_size
            MarketFailure.Kind.INVALID_PACKAGE -> R.string.market_error_invalid_package
            MarketFailure.Kind.INSTALL -> R.string.market_error_install
            MarketFailure.Kind.UNKNOWN -> R.string.market_error_unknown
        },
    )

    /** 市场地址校验原因 -> 文字。 */
    fun urlProblem(problem: MarketUrlProblem): String = tr(
        when (problem) {
            MarketUrlProblem.WHITESPACE -> R.string.market_url_invalid_whitespace
            MarketUrlProblem.QUERY_OR_FRAGMENT -> R.string.market_url_invalid_query
            MarketUrlProblem.FORMAT -> R.string.market_url_invalid_format
            MarketUrlProblem.NO_SCHEME -> R.string.market_url_invalid_scheme
            MarketUrlProblem.NO_HOST -> R.string.market_url_invalid_host
            MarketUrlProblem.USERINFO -> R.string.market_url_invalid_userinfo
            MarketUrlProblem.NOT_HTTPS -> R.string.market_url_invalid_not_https
            MarketUrlProblem.UNKNOWN -> R.string.market_url_invalid_unknown
        },
    )
}
