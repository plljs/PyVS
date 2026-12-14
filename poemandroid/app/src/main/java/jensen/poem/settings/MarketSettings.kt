package jensen.poem.settings

import android.content.SharedPreferences
import jensen.poem.plugin.market.MarketConfig

/** 插件市场设置。[baseUrl] 默认是官方市场(与账号/中继同一服务器,云服务器只开放 27197 一个端口)。 */
const val DEFAULT_MARKET_URL = "https://www.poemai.top:27197"

data class MarketSettingsData(
    val baseUrl: String = DEFAULT_MARKET_URL,
    val reportInstalls: Boolean = true,
    val includePrerelease: Boolean = false,
) {
    fun config(): MarketConfig = MarketConfig(baseUrl, reportInstalls, includePrerelease)
}

/** 存在普通偏好设置里(市场地址不含密钥)。只存校验通过、规范化后的地址。 */
class MarketSettings(private val prefs: SharedPreferences) {
    fun get(): MarketSettingsData = MarketSettingsData(
        baseUrl = prefs.getString(KEY_URL, null)?.takeIf { it.isNotBlank() } ?: DEFAULT_MARKET_URL,
        reportInstalls = prefs.getBoolean(KEY_REPORT, true),
        includePrerelease = prefs.getBoolean(KEY_PRERELEASE, false),
    )

    /** 校验并保存。地址非法时抛 [IllegalArgumentException](原因见 [MarketConfig.normalize])。 */
    fun save(data: MarketSettingsData): MarketSettingsData {
        val origin = MarketConfig.normalize(data.baseUrl)
        val saved = data.copy(baseUrl = origin)
        prefs.edit()
            .putString(KEY_URL, saved.baseUrl)
            .putBoolean(KEY_REPORT, saved.reportInstalls)
            .putBoolean(KEY_PRERELEASE, saved.includePrerelease)
            .apply()
        return saved
    }

    private companion object {
        const val KEY_URL = "base_url"
        const val KEY_REPORT = "report_installs"
        const val KEY_PRERELEASE = "include_prerelease"
    }
}
