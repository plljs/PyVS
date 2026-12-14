package jensen.poem.settings.ui

import jensen.poem.R
import jensen.poem.i18n.tr
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.text.input.KeyboardType
import jensen.poem.ui.components.PoemDialog
import jensen.poem.ui.components.RowValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import jensen.poem.core.agent.SpeedFlags
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemSwitch
import jensen.poem.ui.components.PageScaffold
import jensen.poem.ui.components.RowChevron
import jensen.poem.task.ui.RunMetricsCopy
import jensen.poem.task.ui.TraceSettingsRows

/** 一个工程开关:[id] 用作测试标签,[change] 算出改过这一项之后的整组开关。 */
data class DevSwitch(
    val id: String, val title: String, val subtitle: String, val checked: Boolean, val change: (Boolean) -> SpeedFlags,
)

/** 开发者选项的两组:速度(已验证、默认多半开着)和实验(默认关)。开关的值与存储([SpeedFlags])不变。 */
object DeveloperSwitches {
    fun speed(flags: SpeedFlags): List<DevSwitch> = listOf(
        DevSwitch("adaptive-vision", tr(R.string.dev_adaptive), tr(R.string.dev_adaptive_sub), flags.adaptiveVision) { flags.copy(adaptiveVision = it) },
        DevSwitch("inline-screen", tr(R.string.dev_inline), tr(R.string.dev_inline_sub), flags.inlineScreen) { flags.copy(inlineScreen = it) },
        DevSwitch("batch-steps", tr(R.string.dev_batch), tr(R.string.dev_batch_sub), flags.batchSteps) { flags.copy(batchSteps = it) },
        DevSwitch("deep-links", tr(R.string.dev_deep_links), tr(R.string.dev_deep_links_sub), flags.deepLinks) { flags.copy(deepLinks = it) },
        DevSwitch("light-steps", tr(R.string.dev_light), tr(R.string.dev_light_sub), flags.lightSteps) { flags.copy(lightSteps = it) },
    )

    fun experimental(flags: SpeedFlags): List<DevSwitch> = listOf(
        DevSwitch("replay", tr(R.string.dev_replay), tr(R.string.dev_replay_sub), flags.replay) { flags.copy(replay = it) },
        DevSwitch("parallel-tasks", tr(R.string.dev_parallel), tr(R.string.dev_parallel_sub), flags.parallelTasks) { flags.copy(parallelTasks = it) },
        DevSwitch("structured-compaction", tr(R.string.dev_compaction), tr(R.string.dev_compaction_sub), flags.structuredCompaction) { flags.copy(structuredCompaction = it) },
        DevSwitch("tables-at-birth", tr(R.string.dev_screen_tables), tr(R.string.dev_screen_tables_sub), flags.tablesAtBirth) { flags.copy(tablesAtBirth = it) },
    )
}

/** 「做事方式」一组:任务运行页里的询问 / 自主全局开关。 */
object AutonomyCopy {
    val GROUP: String get() = tr(R.string.dev_group)
    val TITLE: String get() = tr(R.string.dev_autonomy)
    val SUBTITLE: String get() = tr(R.string.dev_autonomy_sub)
}

val DEVELOPER_NOTE: String get() = tr(R.string.dev_note)

/** 当前看图模型的「看图定位已验证」:[model] 是它的模型名。 */
data class GroundingSetting(val model: String, val verified: Boolean)

object GroundingCopy {
    val GROUP: String get() = tr(R.string.cap_vision)
    val TITLE: String get() = tr(R.string.dev_grounding)

    fun subtitle(model: String) = tr(R.string.dev_grounding_sub, model)
}

/**
 * 设置 › 高级与其他 › 开发者选项:速度和实验两组开关;
 * 有看图模型时另有它的「看图定位已验证」([grounding] 为 null 时不显示);最后是「运行统计」的入口([onOpenRunStats] 为 null 时不显示)。
 */
@Composable
fun DeveloperOptionsScreen(
    speed: SpeedFlags,
    onSpeed: (SpeedFlags) -> Unit,
    onBack: () -> Unit,
    grounding: GroundingSetting? = null,
    onGrounding: (Boolean) -> Unit = {},
    onOpenRunStats: (() -> Unit)? = null,
    deviceFiles: Boolean = false,
    onDeviceFiles: (Boolean) -> Unit = {},
    onDeviceDirectories: (() -> Unit)? = null,
    fullscreenFallbackOn: Boolean = true,
    onFullscreenFallbackOn: (Boolean) -> Unit = {},
    fullscreenFallbackSeconds: Int = 3,
    onFullscreenFallbackSeconds: (Int) -> Unit = {},
) {
    var editingFallback by rememberSaveable { mutableStateOf(false) }
    PageScaffold(tr(R.string.settings_developer), onBack) {
        GroupLabel(tr(R.string.dev_speed))
        SwitchGroup(DeveloperSwitches.speed(speed), onSpeed)
        GroupLabel(tr(R.string.dev_experiments))
        SwitchGroup(DeveloperSwitches.experimental(speed), onSpeed) {
            ListRow(null, tr(R.string.dev_device_files), tr(R.string.dev_device_files_sub), onClick = { onDeviceFiles(!deviceFiles) }) {
                PoemSwitch(deviceFiles, onDeviceFiles, Modifier.testTag("dev-device-files"))
            }
            if (onDeviceDirectories != null) {
                ListRow(null, tr(R.string.device_dirs_entry), tr(R.string.device_dirs_entry_sub), onClick = onDeviceDirectories) { RowChevron() }
            }
        }
        if (grounding != null) {
            GroupLabel(GroundingCopy.GROUP)
            GroupCard {
                ListRow(null, GroundingCopy.TITLE, GroundingCopy.subtitle(grounding.model), first = true, onClick = { onGrounding(!grounding.verified) }) {
                    PoemSwitch(grounding.verified, onGrounding, Modifier.testTag("dev-grounding-verified"))
                }
            }
        }
        GroupLabel(tr(R.string.dev_group_capsule))
        GroupCard {
            ListRow(null, tr(R.string.dev_fullscreen_fallback), tr(R.string.dev_fullscreen_fallback_sub), first = true,
                onClick = { onFullscreenFallbackOn(!fullscreenFallbackOn) }) {
                PoemSwitch(fullscreenFallbackOn, onFullscreenFallbackOn, Modifier.testTag("dev-fullscreen-fallback"))
            }
            if (fullscreenFallbackOn) {
                ListRow(null, tr(R.string.dev_fullscreen_fallback_interval), tr(R.string.dev_fullscreen_fallback_interval_sub),
                    onClick = { editingFallback = true }) {
                    RowValue(tr(R.string.dev_fullscreen_fallback_value, fullscreenFallbackSeconds))
                }
            }
        }
        if (editingFallback) {
            var text by rememberSaveable { mutableStateOf(fullscreenFallbackSeconds.toString()) }
            val seconds = text.toIntOrNull()?.takeIf { it in 1..60 }
            PoemDialog(
                onDismissRequest = { editingFallback = false },
                title = { Text(tr(R.string.dev_fullscreen_fallback_interval)) },
                text = {
                    OutlinedTextField(text, { text = it.filter(Char::isDigit).take(2) }, singleLine = true,
                        label = { Text(tr(R.string.dev_fullscreen_fallback_range)) },
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
                },
                confirmButton = {
                    TextButton(enabled = seconds != null, onClick = {
                        if (seconds != null) onFullscreenFallbackSeconds(seconds)
                        editingFallback = false
                    }) { Text(tr(R.string.save)) }
                },
                dismissButton = { TextButton(onClick = { editingFallback = false }) { Text(tr(R.string.cancel)) } },
            )
        }
        GroupLabel(tr(R.string.dev_run_log))
        GroupCard {
            TraceSettingsRows()
            if (onOpenRunStats != null) {
                ListRow(null, RunMetricsCopy.STATS_TITLE, RunMetricsCopy.STATS_SUBTITLE, onClick = onOpenRunStats) { RowChevron() }
            }
        }
        FooterNote(DEVELOPER_NOTE)
    }
}

@Composable
private fun SwitchGroup(switches: List<DevSwitch>, onSpeed: (SpeedFlags) -> Unit, extra: @Composable () -> Unit = {}) {
    GroupCard {
        switches.forEachIndexed { i, s ->
            // 整行都能点:开关小,行大
            ListRow(null, s.title, s.subtitle, first = i == 0, onClick = { onSpeed(s.change(!s.checked)) }) {
                PoemSwitch(s.checked, { onSpeed(s.change(it)) }, Modifier.testTag("dev-${s.id}"))
            }
        }
        extra()
    }
}
