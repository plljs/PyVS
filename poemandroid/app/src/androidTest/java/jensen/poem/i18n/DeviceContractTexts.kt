package jensen.poem.i18n

import android.content.res.Configuration
import androidx.test.platform.app.InstrumentationRegistry
import java.util.Locale
import org.junit.rules.ExternalResource

/** Same ChineseTexts fixture symbol as host tests, backed by Android resources on device. */
class ChineseTexts : ExternalResource() {
    private var previous: UiTexts? = null

    override fun before() {
        previous = UiText.source
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val configuration = Configuration(context.resources.configuration).apply {
            setLocale(Locale.SIMPLIFIED_CHINESE)
        }
        val resources = context.createConfigurationContext(configuration).resources
        UiText.source = ResourceTexts { resources }
    }

    override fun after() {
        UiText.source = previous
    }
}
