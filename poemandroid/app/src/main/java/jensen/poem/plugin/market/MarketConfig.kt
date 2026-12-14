package jensen.poem.plugin.market

import java.net.URI
import java.net.URISyntaxException

/**
 * 市场配置。[baseUrl] 为空表示市场未启用。
 *
 * 只允许 https;`localhost`、`127.0.0.1`、`10.0.2.2` 可以用 http(开发用)。
 * 拒绝带用户名密码、查询参数、片段的地址。[origin] 是规范化后的站点根(无末尾 `/`),
 * 客户端在它后面拼 `/api/v1/plugins`。
 */
data class MarketConfig(
    val baseUrl: String,
    val reportInstalls: Boolean = true,
    val includePrerelease: Boolean = false,
) {
    /** 规范化后的地址;地址非法时构造即抛 [IllegalArgumentException]。 */
    val origin: String = normalize(baseUrl)

    val enabled: Boolean get() = origin.isNotEmpty()

    companion object {
        /** 允许明文 http 的本机地址。 */
        internal val LOCAL_HOSTS = setOf("localhost", "127.0.0.1", "10.0.2.2")

        /**
         * 校验并规范化。空白输入返回空串(未启用);非法输入抛 [IllegalArgumentException]。
         */
        fun normalize(raw: String): String {
            val input = raw.trim()
            if (input.isEmpty()) return ""
            require(input.none { it.isWhitespace() }) { "市场地址不能包含空白字符" }
            require('?' !in input && '#' !in input) { "市场地址不能带查询参数或片段" }
            val uri = try {
                URI(input)
            } catch (e: URISyntaxException) {
                throw IllegalArgumentException("市场地址格式不正确", e)
            }
            val scheme = uri.scheme?.lowercase() ?: throw IllegalArgumentException("市场地址缺少协议")
            val host = uri.host?.lowercase()?.takeIf { it.isNotEmpty() }
                ?: throw IllegalArgumentException("市场地址缺少主机名")
            require(uri.rawUserInfo == null) { "市场地址不能包含用户名或密码" }
            when (scheme) {
                "https" -> Unit
                "http" -> require(host in LOCAL_HOSTS) { "只允许 https 地址(本机地址除外)" }
                else -> throw IllegalArgumentException("只允许 https 地址")
            }
            val port = if (uri.port == -1) "" else ":${uri.port}"
            val path = (uri.rawPath ?: "").trimEnd('/')
            return "$scheme://$host$port$path"
        }
    }
}
