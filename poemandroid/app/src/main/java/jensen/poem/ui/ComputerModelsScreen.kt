package jensen.poem.ui

import jensen.poem.ui.theme.PoemTheme

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.computer.ModelSyncStatus
import jensen.poem.happy.link.SyncProfile
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.InputRow
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.RowChevron
import jensen.poem.ui.components.RowValue
import jensen.poem.ui.components.SelectChip
import jensen.poem.ui.components.TileTone
import jensen.poem.ui.components.ValueTone
import jensen.poem.ui.theme.PoemIcons
import kotlinx.coroutines.launch
import java.util.UUID
import jensen.poem.settings.ui.models.Page

/** 同步状态的一句话(用于两处设置页)。 */
@Composable
fun syncStatusLine(status: ModelSyncStatus, device: String?): Pair<String, ValueTone> = when (status) {
    ModelSyncStatus.Idle -> stringResource(R.string.models_sync_status_idle) to ValueTone.Plain
    ModelSyncStatus.Syncing -> stringResource(R.string.models_sync_status_syncing) to ValueTone.Plain
    ModelSyncStatus.Synced -> stringResource(R.string.models_sync_status_synced, device?.takeIf { it.isNotBlank() } ?: "PC") to ValueTone.Ok
    ModelSyncStatus.NotSynced -> stringResource(R.string.models_sync_status_not_synced) to ValueTone.Warn
    ModelSyncStatus.Failed -> stringResource(R.string.models_sync_status_failed) to ValueTone.Bad
    ModelSyncStatus.KeyMismatch -> stringResource(R.string.models_sync_status_mismatch) to ValueTone.Bad
    ModelSyncStatus.NoAccount -> stringResource(R.string.models_sync_status_no_account) to ValueTone.Warn
}

/**
 * 设置 › 模型 › 电脑对话的供应商:"电脑模式"自己的一套设置(与手机模式的 ProviderStore 互不影响)。
 * 进来先从电脑拉一次;"从电脑同步"才会把电脑的内容导入这一份,手机上改过的不会被自动覆盖。
 */
@Composable
fun ComputerModelsScreen(hub: ComputerHub, onBack: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val state by hub.computerModels().collectAsState()
    val scope = rememberCoroutineScope()
    var editing by rememberSaveable { mutableStateOf<String?>(null) }
    var importNote by remember { mutableStateOf<String?>(null) }
    var adding by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) { hub.syncComputerModels() }
    val c = PoemTheme.colors
    val key = hub.modelAccountKey()
    val pick = state.selectionFor(key)
    val (line, tone) = syncStatusLine(state.status, state.synced?.device)
    BackHandler(onBack = onBack)
    Page(stringResource(R.string.cm_title), onBack) {
        Text(stringResource(R.string.cm_lead), Modifier.padding(top = 4.dp, bottom = 12.dp), style = jensen.poem.ui.theme.PoemType.Body, color = c.ink2)
        GroupCard {
            ListRow(null, stringResource(R.string.models_sync_current), first = true) {
                RowValue(
                    pick?.let { pk -> state.profiles.firstOrNull { it.id == pk.profileId }?.let { "${it.name} · ${pk.model}" } }
                        ?: stringResource(R.string.cm_pick_default),
                )
            }
        }
        GroupLabel(stringResource(R.string.models_sync_group))
        GroupCard {
            ListRow(null, line, first = true, titleColor = if (tone == ValueTone.Bad) c.bad else if (tone == ValueTone.Warn) c.warn else c.ink)
        }
        PoemButton(
            stringResource(R.string.cm_sync_button),
            { scope.launch { hub.syncComputerModels(importProfiles = true) } },
            Modifier.fillMaxWidth().padding(bottom = 4.dp).testTag("cm-sync"),
            kind = ButtonKind.Secondary, size = ButtonSize.Medium, enabled = state.status != ModelSyncStatus.Syncing,
        )
        FooterNote(stringResource(R.string.models_api_sync_note))
        PoemButton(stringResource(R.string.models_sync_import_phone), {
            val synced = state.synced
            importNote = if (synced == null) jensen.poem.i18n.tr(R.string.models_sync_import_none) else {
                val result = jensen.poem.settings.ComputerImport.import(
                    jensen.poem.settings.ProviderStore.get(context), synced.profiles, synced.activeProfileId)
                val done = jensen.poem.i18n.tr(R.string.models_sync_import_done, result.total, result.added, result.updated)
                if (result.rejectedKeys > 0) done + "\n" + jensen.poem.i18n.tr(R.string.models_sync_key_rejected) else done
            }
        }, Modifier.fillMaxWidth(), kind = ButtonKind.Tonal, enabled = state.synced != null && state.status != ModelSyncStatus.Syncing)
        importNote?.let { FooterNote(it) }
        GroupLabel(stringResource(R.string.cm_providers))
        if (state.profiles.isEmpty()) FooterNote(stringResource(R.string.cm_empty))
        else GroupCard {
            state.profiles.forEachIndexed { i, p ->
                val models = (p.models + p.model).filter { it.isNotBlank() }.distinct().size
                val inUse = pick?.profileId == p.id
                // 当前选用的显示正在用的模型;没选用的显示它的默认模型。点一行 = 选用(沿用已选模型,否则取默认/第一个);编辑在右侧箭头。
                val shownModel = if (inUse) pick?.model else p.model.ifBlank { p.models.firstOrNull().orEmpty() }
                ListRow(
                    null, p.name.ifBlank { p.id },
                    listOf(shownModel.orEmpty().ifBlank { "-" }, stringResource(R.string.cm_models_count, models), stringResource(if (p.apiKey.isNotEmpty()) R.string.models_sync_key_set else R.string.models_sync_key_none)).joinToString(" · "),
                    first = i == 0,
                    onClick = {
                        val m = (if (inUse) pick?.model else null) ?: p.model.ifBlank { p.models.firstOrNull().orEmpty() }
                        if (m.isNotBlank()) hub.selectComputerModel(jensen.poem.happy.link.ComputerModelPick(p.id, m)) else editing = p.id
                    },
                ) {
                    if (inUse) RowValue(stringResource(R.string.models_sync_in_use), ValueTone.Ok)
                    TextButton(onClick = { editing = p.id }) { Text(stringResource(R.string.cm_edit_btn)) }
                }
            }
        }
        GroupCard {
            ListRow(PoemIcons.Plus, stringResource(R.string.cm_add), first = true, titleColor = c.accent, tone = TileTone.Accent, onClick = { adding = true })
        }
    }
    val target = editing?.let { id -> state.profiles.firstOrNull { it.id == id } }
    if (target != null || adding) {
        ProfileDialog(
            initial = target ?: SyncProfile(id = "phone-" + UUID.randomUUID().toString().take(8), kind = "openai-compat"),
            isNew = target == null,
            onSave = { hub.saveComputerProfile(it); editing = null; adding = false },
            onDelete = if (target != null) ({ hub.removeComputerProfile(target.id); editing = null }) else null,
            onDismiss = { editing = null; adding = false },
        )
    }
}

private val KINDS = listOf("openai-compat", "anthropic", "gemini", "openai-responses")

/** 改一个电脑对话供应商:名称、接口类型、地址、Key(留空不改)、默认模型和模型列表。电脑的其余字段(extra)不显示、原样保留。 */
@Composable
private fun ProfileDialog(initial: SyncProfile, isNew: Boolean, onSave: (SyncProfile) -> Unit, onDelete: (() -> Unit)?, onDismiss: () -> Unit) {
    var name by remember { mutableStateOf(initial.name) }
    var kind by remember { mutableStateOf(initial.kind) }
    var url by remember { mutableStateOf(initial.baseUrl) }
    var key by remember { mutableStateOf("") }
    var model by remember { mutableStateOf(initial.model) }
    var models by remember { mutableStateOf(initial.models.joinToString(", ")) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.cm_edit_title)) },
        text = {
            androidx.compose.foundation.layout.Column {
                androidx.compose.foundation.layout.Row(Modifier.fillMaxWidth().padding(bottom = 8.dp), horizontalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(6.dp)) {
                    // 四个短名一行放得下
                    KINDS.forEach { k -> SelectChip(k.removePrefix("openai-").take(8), kind == k, { kind = k }, small = true) }
                }
                InputRow(stringResource(R.string.cm_name), name, { name = it }, "OpenAI", first = true, labelWidth = 64.dp)
                InputRow(stringResource(R.string.cm_url), url, { url = it }, "https://…", keyboard = androidx.compose.ui.text.input.KeyboardType.Uri, labelWidth = 64.dp)
                InputRow(
                    stringResource(R.string.cm_key), key, { key = it },
                    if (isNew) "sk-…" else stringResource(R.string.cm_key_keep), secret = true, labelWidth = 64.dp,
                )
                InputRow(stringResource(R.string.cm_model), model, { model = it }, "gpt-4o", labelWidth = 64.dp)
                InputRow(stringResource(R.string.cm_models), models, { models = it }, "a, b", labelWidth = 64.dp)
            }
        },
        confirmButton = {
            TextButton(onClick = {
                val list = models.split(',', '，', '\n').map { it.trim() }.filter { it.isNotEmpty() }.let { l -> if (model.isNotBlank() && model.trim() !in l) listOf(model.trim()) + l else l }
                onSave(initial.copy(name = name.trim(), kind = kind, baseUrl = url.trim(), apiKey = key.trim(), model = model.trim().ifEmpty { list.firstOrNull().orEmpty() }, models = list))
            }) { Text(stringResource(R.string.cm_save)) }
        },
        dismissButton = {
            Row {
                onDelete?.let { TextButton(onClick = it) { Text(stringResource(R.string.cm_delete), color = PoemTheme.colors.bad) } }
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.cm_cancel)) }
            }
        },
    )
}

