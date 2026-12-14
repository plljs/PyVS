package jensen.poem.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.happy.link.ComputerLink
import androidx.compose.runtime.collectAsState
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.RadioRow
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.put

/** 电脑返回的一个权限预设(有几个显示几个)。 */
private data class PresetItem(val id: String, val restricted: Boolean)

private fun JsonObject.parsePresets(): List<PresetItem> =
    (this["presets"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.mapNotNull { o ->
        val id = (o["id"] as? JsonPrimitive)?.contentOrNull ?: return@mapNotNull null
        PresetItem(id, ((o["restricted"] as? JsonPrimitive)?.contentOrNull ?: "true") == "true")
    }

@Composable
private fun presetTitle(id: String) = when (id) {
    "ask_external" -> stringResource(R.string.perm_ask_external)
    "risk_only" -> stringResource(R.string.perm_risk_only)
    "full_access" -> stringResource(R.string.perm_full_access)
    else -> id
}

@Composable
private fun presetSub(id: String): String? = when (id) {
    "ask_external" -> stringResource(R.string.perm_ask_external_sub)
    "risk_only" -> stringResource(R.string.perm_risk_only_sub)
    "full_access" -> stringResource(R.string.perm_full_access_sub)
    else -> null
}

/**
 * 输入框旁的"权限"面板:读电脑上的权限预设(电脑返回几个就显示几个)和当前选中的,点一个就在电脑上生效。
 * 切到"完全访问"(不再询问)前要二次确认。[chatId] 是当前电脑对话(权限按它所在的工作区保存)。
 */
@Composable
@OptIn(ExperimentalMaterial3Api::class)
fun ComputerPermissionSheet(hub: ComputerHub, chatId: String?, onDismiss: () -> Unit) {
    val presence by hub.presence.collectAsState()
    val c = PoemTheme.colors
    val scope = rememberCoroutineScope()
    var presets by remember { mutableStateOf<List<PresetItem>>(emptyList()) }
    var current by remember { mutableStateOf<String?>(null) }
    var status by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var confirm by remember { mutableStateOf<PresetItem?>(null) }
    val changedText = stringResource(R.string.perm_changed)
    val offlineText = stringResource(R.string.perm_offline)

    suspend fun load() {
        loading = true
        try {
            val r = hub.callComputer("permission.list", buildJsonObject { chatId?.let { put("id", it) } })
            presets = r.parsePresets()
            current = (r["current"] as? JsonPrimitive)?.takeIf { it.isString }?.content
            status = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            status = e.message?.takeIf { it.isNotBlank() } ?: offlineText
        } finally {
            loading = false
        }
    }

    fun apply(item: PresetItem) {
        scope.launch {
            try {
                hub.callComputer("permission.set", buildJsonObject { chatId?.let { put("id", it) }; put("preset", item.id) })
                status = changedText
                load()
                status = changedText
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                status = e.message ?: e.javaClass.simpleName
            }
        }
    }

    LaunchedEffect(hub) { hub.checkPresence() }
    LaunchedEffect(chatId, presence) {
        if (presence == ComputerLink.Online) load() else { loading = false; confirm = null }
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = c.surface, shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 8.dp).testTag("permission-sheet")) {
            Text(stringResource(R.string.perm_title), Modifier.padding(horizontal = 16.dp), style = PoemType.Title, color = c.ink)
            if (presence != ComputerLink.Online) ComputerAvailabilityNote(hub, presence)
            else
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                if (presets.isEmpty()) FooterNote(if (loading) stringResource(R.string.perm_loading) else (status ?: offlineText))
                else {
                    GroupCard {
                        presets.forEachIndexed { i, p ->
                            RadioRow(
                                presetTitle(p.id), selected = current == p.id, first = i == 0, subtitle = presetSub(p.id),
                                onClick = { if (current != p.id) { if (!p.restricted) confirm = p else apply(p) } },
                            )
                        }
                    }
                    if (current == null) FooterNote(stringResource(R.string.perm_unset))
                    status?.let { FooterNote(it) }
                }
            }
        }
    }
    confirm?.let { item ->
        AlertDialog(
            onDismissRequest = { confirm = null },
            title = { Text(presetTitle(item.id)) },
            text = { Text(stringResource(R.string.perm_confirm_full)) },
            confirmButton = { TextButton(onClick = { confirm = null; apply(item) }) { Text(stringResource(R.string.perm_confirm)) } },
            dismissButton = { TextButton(onClick = { confirm = null }) { Text(stringResource(R.string.perm_cancel)) } },
        )
    }
}
