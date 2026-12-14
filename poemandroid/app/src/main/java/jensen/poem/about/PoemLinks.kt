package jensen.poem.about

import jensen.poem.R
import jensen.poem.i18n.tr
import java.net.URLEncoder

/** Poem links remain unset until the project publishes its own official endpoints. */
object PoemLinks {
    val REPO: String? = null
    val REPO_LABEL: String? = null
    val README: String? = null
    val RELEASES: String? = null
    val NEW_ISSUE: String? = null
    val X: String? = null
    val X_HANDLE: String? = null
    /** Poem release feed is opt-in until Poem has its own published APK repository. */
    val RELEASES_API: String? = "${jensen.poem.BuildConfig.POEM_UPDATE_BASE_URL}/api/site/updates/latest?platform=android&channel=${jensen.poem.BuildConfig.POEM_UPDATE_CHANNEL}"
    val RELEASES_URL: String? = "${jensen.poem.BuildConfig.POEM_UPDATE_BASE_URL}/download/"

    data class Device(
        val manufacturer: String,
        val model: String,
        val androidRelease: String,
        val sdk: Int,
        val versionName: String,
        val build: String,
    )

    fun issueBody(d: Device): String {
        val model = if (d.model.startsWith(d.manufacturer, ignoreCase = true)) d.model else "${d.manufacturer} ${d.model}"
        return tr(R.string.issue_body, model.trim(), d.androidRelease, d.sdk, d.versionName, d.build)
    }

    fun issueUrl(d: Device): String? = NEW_ISSUE?.let { base ->
        "$base?title=&body=${URLEncoder.encode(issueBody(d), "UTF-8").replace("+", "%20") }"
    }

}
