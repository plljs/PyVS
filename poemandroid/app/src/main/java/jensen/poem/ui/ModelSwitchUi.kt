package jensen.poem.ui

import jensen.poem.ui.theme.PoemTheme

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import jensen.poem.PoemApp
import jensen.poem.R
import jensen.poem.core.model.ModelRole
import jensen.poem.happy.link.ComputerModelPick
import jensen.poem.settings.ModelOptions
import jensen.poem.settings.ProviderStore
import jensen.poem.ui.components.BarIconButton
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.RadioRow
import jensen.poem.ui.components.RowChevron
import jensen.poem.ui.components.RowValue
import jensen.poem.ui.components.StateCard
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemType
import jensen.poem.settings.ui.models.ModelIdStyle
import jensen.poem.settings.hasKey
import jensen.poem.settings.configFor
import jensen.poem.settings.setReasoningEffort
import jensen.poem.settings.ReasoningOptions
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** 底部弹层里的一个供应商:可选的模型,和现在选中的模型(没选中为 null)。 */
class SwitchEntry(val id: String, val name: String, val models: List<String>, val hasKey: Boolean, val selectedModel: String?, val effort: String? = null, val effortLevels: List<String> = emptyList())

/**
 * 切换供应商和模型的底部弹层:先选供应商,再选它的模型;最下面是"管理供应商 / 修改 API"。
 * Poem 手机模式和"电脑"对话共用;[top] 放在供应商列表前面(例如"电脑当前设置")。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ModelSwitchSheet(
    title: String,
    current: String,
    entries: List<SwitchEntry>,
    onPick: (providerId: String, model: String) -> Unit,
    effort: String? = null,
    onEffort: ((String?) -> Unit)? = null,
    onManage: () -> Unit,
    onDismiss: () -> Unit,
    top: (@Composable () -> Unit)? = null,
) {
    val c = PoemTheme.colors
    var open by remember { mutableStateOf<String?>(entries.firstOrNull { it.selectedModel != null }?.id.takeIf { entries.size == 1 }) }
    val entry = entries.firstOrNull { it.id == open }
    ModalBottomSheet(
        onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = c.surface, shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 8.dp).testTag("model-switch-sheet")) {
            Text(title, Modifier.padding(horizontal = 16.dp), style = PoemType.Title, color = c.ink)
            Text(current, Modifier.padding(start = 16.dp, end = 16.dp, top = 2.dp, bottom = 8.dp), style = PoemType.Caption, color = c.ink3, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                if (entry == null) {
                    top?.invoke()
                    if (entries.isEmpty()) {
                        Text(stringResource(R.string.poem_switch_none), Modifier.padding(16.dp), style = PoemType.Body, color = c.ink3)
                    } else {
                        Text(stringResource(R.string.poem_switch_providers), Modifier.padding(horizontal = 16.dp, vertical = 6.dp), style = PoemType.Label, color = c.ink3)
                        entries.forEachIndexed { i, e ->
                            ListRow(
                                null, e.name, e.selectedModel, first = i == 0,
                                onClick = { open = e.id },
                            ) {
                                RowValue(stringResource(if (e.hasKey) R.string.models_sync_key_set else R.string.models_sync_key_none))
                                RowChevron()
                            }
                        }
                    }
                } else {
                    ListRow(PoemIcons.Back, stringResource(R.string.poem_switch_models, entry.name), first = true, onClick = { open = null })
                    if (entry.models.isEmpty()) {
                        Text(stringResource(R.string.poem_switch_no_models), Modifier.padding(16.dp), style = PoemType.Caption, color = c.ink3)
                    }
                    entry.models.forEachIndexed { i, m ->
                        RadioRow(m, selected = entry.selectedModel == m, first = false, titleStyle = ModelIdStyle, onClick = { onPick(entry.id, m) })
                    }
                    if (entry.selectedModel != null && onEffort != null) {
                        Text("思考强度", Modifier.padding(start = 16.dp, top = 12.dp), style = PoemType.Label, color = c.ink3)
                        GroupCard {
                            (listOf(null) + entry.effortLevels).forEachIndexed { i, level ->
                                RadioRow(level ?: "默认", selected = effort == level, first = i == 0,
                                    onClick = { onEffort(level) })
                            }
                        }
                        Text("思考强度仅对当前所选模型生效。", Modifier.padding(horizontal = 16.dp, vertical = 8.dp), style = PoemType.Caption, color = c.ink3)
                    }
                }
            }
            ListRow(PoemIcons.Gear, stringResource(R.string.poem_switch_manage), onClick = { onDismiss(); onManage() }) { RowChevron() }
        }
    }
}

/** Poem 手机模式聊天标题栏上的切换按钮:点开选供应商和模型,选择写进 ProviderStore 的主模型。 */
@Composable
fun PoemModelButton(onManage: () -> Unit) {
    val context = LocalContext.current
    val store = remember { runCatching { ProviderStore.get(context) }.getOrNull() } ?: return
    val providers by store.providers.collectAsState()
    val configs by store.configs.collectAsState()
    val roles by store.roles.collectAsState()
    var show by remember { mutableStateOf(false) }
    BarIconButton(PoemIcons.Spark, stringResource(R.string.poem_switch_title), { show = true })
    if (show) {
        val main = roles.main?.let { id -> configs.firstOrNull { it.id == id } }
        val entries = providers.map { p ->
            SwitchEntry(
                p.id, jensen.poem.settings.ProviderConnection.run { p.name.ifBlank { nameForUrl(p.baseUrl) } },
                ModelOptions.ofProvider(p, configs).map { it.id }, store.hasKey(p.id),
                main?.takeIf { it.providerId == p.id }?.model,
                roles.reasoningEffort(ModelRole.Main),
                main?.takeIf { it.providerId == p.id }
                    ?.let { cfg -> ReasoningOptions.of(cfg, p.models?.firstOrNull { it.id == cfg.model })?.levels }.orEmpty(),
            )
        }
        ModelSwitchSheet(
            title = stringResource(R.string.poem_switch_title),
            current = ModelSwitchCopy.current(store),
            entries = entries,
            onPick = { pid, model ->
                val p = store.provider(pid) ?: return@ModelSwitchSheet
                val caps = ModelOptions.ofProvider(p, store.list()).firstOrNull { it.id == model }?.capabilities ?: ModelOptions.baseOf(p)
                store.use(ModelRole.Main, pid, model, caps)
            },
            effort = roles.reasoningEffort(ModelRole.Main),
            // Render only effort levels advertised for this exact model by the provider catalog.
            onEffort = { store.setReasoningEffort(ModelRole.Main, it) },
            onManage = onManage,
            onDismiss = { show = false },
        )
    }
}

/** "电脑"对话标题栏上的切换按钮:点开选电脑的哪个供应商和模型。 */
@Composable
fun ComputerModelButton(onManage: () -> Unit) {
    var show by remember { mutableStateOf(false) }
    BarIconButton(PoemIcons.Spark, stringResource(R.string.cm_pick_title), { show = true })
    if (show) ComputerModelSheet(onManage = onManage, onDismiss = { show = false })
}

/**
 * 选电脑的供应商和模型(随每条消息发出;进来时顺手从电脑同步一次)。输入栏和标题栏共用这一个面板。
 */
@Composable
fun ComputerModelSheet(onManage: () -> Unit, onDismiss: () -> Unit) {
    val hub = (LocalContext.current.applicationContext as? PoemApp)?.computers ?: return
    val state by hub.computerModels().collectAsState()
    LaunchedEffect(Unit) { hub.syncComputerModels() }
    val pick = state.selectionFor(hub.modelAccountKey())
    val entries = state.profiles.map { p ->
        val selected = pick?.takeIf { it.profileId == p.id }
        val levels = runCatching {
            p.extra?.get("reasoning_efforts_by_model")?.jsonObject?.get(selected?.model)
                ?.jsonArray?.mapNotNull { it.jsonPrimitive.content }
        }.getOrNull().orEmpty()
        SwitchEntry(p.id, p.name.ifBlank { p.id }, (p.models + p.model).filter { it.isNotBlank() }.distinct(), p.apiKey.isNotEmpty(), selected?.model,
            selected?.reasoningEffort, levels)
    }
    ModelSwitchSheet(
        title = stringResource(R.string.cm_pick_title),
        current = pick?.let { pk -> "${state.profiles.firstOrNull { it.id == pk.profileId }?.name.orEmpty()} · ${pk.model}" }
            ?: stringResource(R.string.cm_pick_default),
        entries = entries,
        onPick = { pid, model -> hub.selectComputerModel(ComputerModelPick(pid, model)) },
        effort = pick?.reasoningEffort,
        onEffort = { level -> pick?.let { hub.selectComputerModel(it.copy(reasoningEffort = level)) } },
        onManage = onManage,
        onDismiss = onDismiss,
        top = {
            GroupCard {
                RadioRow(
                    stringResource(R.string.cm_pick_default), selected = pick == null, first = true,
                    subtitle = stringResource(R.string.cm_pick_default_sub),
                    onClick = { hub.selectComputerModel(null); onDismiss() },
                )
            }
        },
    )
}

/** 设置 › 模型页顶部的"当前使用:供应商 · 模型"卡片。 */
@Composable
fun CurrentModelCard(store: ProviderStore) {
    val providers by store.providers.collectAsState()
    val roles by store.roles.collectAsState()
    val configs by store.configs.collectAsState()
    val line = remember(providers, roles, configs) { ModelSwitchCopy.current(store) }
    StateCard(PoemIcons.Spark, line, stringResource(R.string.models_sync_current), modifier = Modifier.testTag("current-model-card"))
}

object ModelSwitchCopy {
    /** "供应商 · 模型",没选主模型时是"未设置"。 */
    fun current(store: ProviderStore): String {
        val cfg = store.configFor(ModelRole.Main) ?: return jensen.poem.i18n.tr(R.string.models_sync_not_set)
        val name = store.provider(cfg.providerId)?.name?.takeIf { it.isNotBlank() } ?: cfg.name
        return if (name.isBlank()) cfg.model else "$name · ${cfg.model}"
    }
}

/**
 * 设置 › 模型页顶部:当前使用卡片,"从电脑同步"(把电脑的供应商导入手机模式)和进入"电脑对话的供应商"(电脑模式那一套)。
 * 没有电脑账号([computers] 为 null 或没登录)时只有当前使用卡片。
 */
@Composable
fun ModelsHeader(store: ProviderStore, computers: jensen.poem.computer.ComputerHub?, onOpenComputerModels: (() -> Unit)?, onOpenComputerSettings: (() -> Unit)? = null) {
    CurrentModelCard(store)
    if (computers == null || !computers.hasRelay) return
    GroupCard {
        onOpenComputerModels?.let { open ->
            ListRow(PoemIcons.Refresh, stringResource(R.string.models_api_sync),
                stringResource(R.string.models_api_sync_note), first = true, onClick = open) { RowChevron() }
        }
    }
}
