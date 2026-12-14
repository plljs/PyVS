package jensen.poem.ui

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import jensen.poem.R
import jensen.poem.ui.components.*
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.voice.WakeWordService
import jensen.poem.voice.WakeWordSettings
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun WakeWordSettingsScreen(active: Boolean, onToggle: () -> Unit, onBack: () -> Unit) {
    val context = LocalContext.current
    val settings = remember { WakeWordSettings(context) }
    val scope = rememberCoroutineScope()
    var phrase by rememberSaveable { mutableStateOf(settings.phrase) }
    var waiting by remember { mutableStateOf(settings.showWaiting) }
    var pauseOff by remember { mutableStateOf(settings.pauseWhenScreenOff) }
    var speed by remember { mutableStateOf(settings.chunkMs) }
    var saving by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf(false) }
    var saved by remember { mutableStateOf(false) }
    PageScaffold(stringResource(R.string.wake_settings_title), onBack) {
        GroupLabel(stringResource(R.string.wake_group_activation))
        GroupCard {
            ListRow(null, stringResource(R.string.wake_enable), first = true) { PoemSwitch(active, { onToggle() }) }
        }
        FooterNote(stringResource(R.string.wake_local_privacy))
        GroupLabel(stringResource(R.string.wake_phrase_title))
        GroupCard {
            InputRow(stringResource(R.string.wake_phrase_title), phrase, { phrase = it.take(12); saved = false; error = false }, WakeWordSettings.DEFAULT_PHRASE, first = true)
        }
        FooterNote(stringResource(R.string.wake_phrase_hint))
        PoemButton(stringResource(R.string.acct_save), {
            saving = true
            scope.launch {
                try {
                    val keyword = withContext(Dispatchers.Default) { WakeWordSettings.keyword(context, phrase) }
                    error = keyword == null
                    if (keyword != null) {
                        settings.phrase = phrase.trim()
                        WakeWordService.reload(context)
                        saved = true
                    }
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (_: Exception) {
                    error = true
                } finally { saving = false }
            }
        }, Modifier.fillMaxWidth(), enabled = !saving && phrase.isNotBlank())
        if (error) Text(stringResource(R.string.wake_phrase_invalid), color = PoemTheme.colors.bad)
        if (saved) FooterNote(stringResource(R.string.acct_saved))
        GroupLabel(stringResource(R.string.wake_group_power))
        GroupCard {
            ListRow(null, stringResource(R.string.wake_pause_screen_off), first = true) {
                PoemSwitch(pauseOff, { pauseOff = it; settings.pauseWhenScreenOff = it; WakeWordService.reload(context) })
            }
        }
        FooterNote(stringResource(R.string.wake_pause_screen_off_note))
        GroupLabel(stringResource(R.string.wake_group_speed))
        GroupCard {
            val labels = listOf(R.string.wake_speed_fast, R.string.wake_speed_medium, R.string.wake_speed_slow)
            WakeWordSettings.SPEEDS.forEachIndexed { i, ms ->
                RadioRow(stringResource(labels[i]), speed == ms, {
                    speed = ms; settings.chunkMs = ms; WakeWordService.reload(context)
                }, first = i == 0)
            }
        }
        FooterNote(stringResource(R.string.wake_speed_note))
        GroupLabel(stringResource(R.string.wake_group_display))
        GroupCard {
            ListRow(null, stringResource(R.string.wake_show_waiting), stringResource(R.string.wake_show_waiting_note), first = true) {
                PoemSwitch(waiting, { waiting = it; settings.showWaiting = it; WakeWordService.refreshDisplay(context) })
            }
        }
    }
}
