package jensen.poem.ui.market

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.settings.MarketSettings
import jensen.poem.settings.MarketSettingsData
import jensen.poem.ui.components.FieldBox
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PageScaffold
import jensen.poem.ui.components.PoemSwitch
import jensen.poem.ui.theme.PoemTheme

/** 市场设置:地址(非法时说明原因)、回报安装开关、预发布开关。 */
@Composable
fun MarketSettingsScreen(settings: MarketSettings, onBack: () -> Unit) {
    val initial = remember { settings.get() }
    var url by remember { mutableStateOf(initial.baseUrl) }
    var reportInstalls by remember { mutableStateOf(initial.reportInstalls) }
    var includePrerelease by remember { mutableStateOf(initial.includePrerelease) }
    var problem by remember { mutableStateOf<String?>(null) }
    var saved by remember { mutableStateOf(false) }

    /** 保存全部设置;地址非法时不保存任何内容,只显示原因。 */
    fun save(next: MarketSettingsData) {
        try {
            settings.save(next)
            problem = null
            saved = true
        } catch (e: IllegalArgumentException) {
            problem = MarketTexts.urlProblem(MarketUrlCopy.problemOf(e))
            saved = false
        }
    }

    /** 开关只改自己那一项。地址用输入框里的当前值:没提交的输入会一并保存,但它必须通过校验。 */
    fun saveSwitch(report: Boolean, prerelease: Boolean) {
        save(MarketSettingsData(url, report, prerelease))
    }

    PageScaffold(stringResource(R.string.market_settings_title), onBack) {
        GroupCard {
            Column(Modifier.fillMaxWidth().padding(16.dp)) {
                FieldBox(
                    label = stringResource(R.string.market_url_label),
                    value = url,
                    onChange = { url = it; saved = false },
                    placeholder = stringResource(R.string.market_url_placeholder),
                    onDone = { save(MarketSettingsData(url, reportInstalls, includePrerelease)) },
                )
                FooterNote(stringResource(R.string.market_url_hint))
                problem?.let { Text(it, color = PoemTheme.colors.bad, modifier = Modifier.padding(top = 4.dp)) }
                if (saved) Text(stringResource(R.string.market_url_saved), color = PoemTheme.colors.ok, modifier = Modifier.padding(top = 4.dp))
            }
        }
        GroupCard {
            ListRow(null, stringResource(R.string.market_report_installs), first = true) {
                PoemSwitch(reportInstalls, { on ->
                    reportInstalls = on
                    saveSwitch(on, includePrerelease)
                })
            }
            ListRow(null, stringResource(R.string.market_include_prerelease)) {
                PoemSwitch(includePrerelease, { on ->
                    includePrerelease = on
                    saveSwitch(reportInstalls, on)
                })
            }
        }
    }
}
