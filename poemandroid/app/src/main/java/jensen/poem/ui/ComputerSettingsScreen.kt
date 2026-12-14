package jensen.poem.ui

import jensen.poem.ui.theme.PoemTheme

import androidx.activity.compose.BackHandler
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.computer.ComputerList
import jensen.poem.happy.link.RelayException
import jensen.poem.happy.link.ComputerLink
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.InputRow
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.RadioRow
import jensen.poem.ui.components.RowChevron
import jensen.poem.ui.components.RowValue
import jensen.poem.ui.components.ValueTone
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.put
import jensen.poem.settings.ui.models.Page

private data class McpRow(val id: String, val name: String, val enabled: Boolean, val status: String)
private data class PluginRow(val id: String, val name: String, val enabled: Boolean, val version: String)

private data class ComputerSnapshot(
    val workDir: String = "",
    val model: String = "",
    val memory: String = "",
    val preset: String? = null,
    val mcp: List<McpRow> = emptyList(),
    val plugins: List<PluginRow> = emptyList(),
)

private fun JsonObject.text(key: String): String = (this[key] as? JsonPrimitive)?.contentOrNull.orEmpty()

private val PRESETS = listOf(
    Triple("full_access", R.string.cs_perm_full, R.string.cs_perm_full_sub),
    Triple("ask_external", R.string.cs_perm_ask, R.string.cs_perm_ask_sub),
    Triple("risk_only", R.string.cs_perm_risk, R.string.cs_perm_risk_sub),
)

/**
 * 设置 › 电脑设置:读电脑上的工作目录、权限模式、MCP 服务和插件,并能直接改(立即在电脑上生效)。
 * 工作目录和权限按"最近更新的电脑对话"生效(电脑端的这两项是按对话/工作区保存的)。
 */
@Composable
fun ComputerSettingsScreen(hub: ComputerHub, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val list by hub.list.collectAsState()
    val presence by hub.presence.collectAsState()
    val chatId = (list as? ComputerList.Ready)?.items?.firstOrNull()?.agentId
    var snap by remember { mutableStateOf<ComputerSnapshot?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var note by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var editDir by remember { mutableStateOf(false) }
    val c = PoemTheme.colors
    val done = stringResource(R.string.cs_done)
    val failedFmt = stringResource(R.string.cs_failed, "%s")

    suspend fun load() {
        if (presence != ComputerLink.Online) { loading = false; return }
        loading = true
        error = null
        try {
            val s = hub.callComputer("settings.get")
            val perm = chatId?.let { runCatching { hub.callComputer("permission.get", buildJsonObject { put("id", it) }) }.getOrNull() }
            val mcp = runCatching { hub.callComputer("mcp.list") }.getOrNull()
            val plugins = runCatching { hub.callComputer("plugins.list") }.getOrNull()
            snap = ComputerSnapshot(
                workDir = s.text("workingDirectory"), model = listOf(s.text("provider"), s.text("model")).filter { it.isNotBlank() }.joinToString(" · "),
                memory = s.text("memoryMode"),
                preset = (perm?.get("preset") as? JsonPrimitive)?.takeIf { it !is JsonNull }?.contentOrNull,
                mcp = (mcp?.get("servers") as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.map {
                    val st = it.text("status").ifBlank { it.text("state") }
                    McpRow(it.text("id").ifBlank { it.text("name") }, it.text("name").ifBlank { it.text("id") }, it["disabled"].let { d -> (d as? JsonPrimitive)?.booleanOrNull != true }, st)
                },
                plugins = (plugins?.get("plugins") as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }.map {
                    PluginRow(it.text("id"), it.text("name").ifBlank { it.text("id") }, (it["enabled"] as? JsonPrimitive)?.booleanOrNull == true, it.text("version"))
                },
            )
        } catch (e: CancellationException) {
            throw e
        } catch (e: RelayException) {
            error = AccountErrors.message(e)
        } catch (e: Exception) {
            error = UserFacingError.message(e)
        } finally {
            loading = false
        }
    }

    /** 调一次电脑的修改接口;成功后重新读一遍,让页面显示电脑上的真实状态。 */
    fun change(method: String, params: JsonObject) {
        scope.launch {
            try {
                hub.callComputer(method, params)
                note = done
                load()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                note = failedFmt.replace("%s", (e as? RelayException)?.let(AccountErrors::message) ?: UserFacingError.message(e))
            }
        }
    }

    LaunchedEffect(hub) { hub.checkPresence() }
    LaunchedEffect(chatId, presence) { if (presence == ComputerLink.Online) load() else { loading = false; editDir = false } }
    BackHandler(onBack = onBack)
    Page(stringResource(R.string.cs_title), onBack) {
        Text(stringResource(R.string.cs_lead), Modifier.padding(top = 4.dp, bottom = 12.dp), style = jensen.poem.ui.theme.PoemType.Body, color = c.ink2)
        if (presence != ComputerLink.Online) {
            ComputerAvailabilityNote(hub, presence)
            return@Page
        }
        val s = snap
        if (s == null) {
            FooterNote(if (loading) stringResource(R.string.cs_loading) else (error ?: stringResource(R.string.cs_offline)))
            PoemButton(stringResource(R.string.cs_retry), { scope.launch { load() } }, Modifier.fillMaxWidth().testTag("cs-retry"), kind = ButtonKind.Secondary, size = ButtonSize.Medium, enabled = !loading)
            return@Page
        }
        note?.let { FooterNote(it, Modifier.testTag("cs-note")) }

        GroupLabel(stringResource(R.string.cs_group_basic))
        GroupCard {
            ListRow(null, stringResource(R.string.cs_workdir), s.workDir.ifBlank { "-" }, first = true, onClick = { if (chatId != null) editDir = true }) { RowChevron() }
            ListRow(null, stringResource(R.string.cs_model)) { RowValue(s.model.ifBlank { "-" }) }
            ListRow(null, stringResource(R.string.cs_memory)) { RowValue(s.memory.ifBlank { "-" }) }
        }
        if (chatId == null) FooterNote(stringResource(R.string.cs_pick_chat))

        GroupLabel(stringResource(R.string.cs_group_perm))
        GroupCard {
            PRESETS.forEachIndexed { i, (key, title, sub) ->
                RadioRow(
                    stringResource(title), selected = s.preset == key, first = i == 0, subtitle = stringResource(sub),
                    onClick = { if (chatId != null) change("permission.set", buildJsonObject { put("id", chatId); put("preset", key) }) },
                )
            }
        }
        if (s.preset == null) FooterNote(stringResource(R.string.cs_perm_unset))

        GroupLabel(stringResource(R.string.cs_group_mcp))
        if (s.mcp.isEmpty()) FooterNote(stringResource(R.string.cs_mcp_none))
        else GroupCard {
            s.mcp.forEachIndexed { i, m ->
                ListRow(null, m.name, m.status.ifBlank { null }, first = i == 0, onClick = {
                    change("mcp.toggle", buildJsonObject { put("id", m.id); put("enabled", !m.enabled) })
                }) { RowValue(stringResource(if (m.enabled) R.string.cs_on else R.string.cs_off), if (m.enabled) ValueTone.Ok else ValueTone.Plain) }
            }
        }

        GroupLabel(stringResource(R.string.cs_group_plugins))
        if (s.plugins.isEmpty()) FooterNote(stringResource(R.string.cs_plugins_none))
        else GroupCard {
            s.plugins.forEachIndexed { i, p ->
                ListRow(null, p.name, p.version.ifBlank { null }, first = i == 0, onClick = {
                    change("plugins.toggle", buildJsonObject { put("id", p.id); put("enabled", !p.enabled) })
                }) { RowValue(stringResource(if (p.enabled) R.string.cs_on else R.string.cs_off), if (p.enabled) ValueTone.Ok else ValueTone.Plain) }
            }
        }
    }

    if (editDir && chatId != null) {
        var path by remember { mutableStateOf(snap?.workDir.orEmpty()) }
        AlertDialog(
            onDismissRequest = { editDir = false },
            title = { Text(stringResource(R.string.cs_workdir_title)) },
            text = { InputRow(stringResource(R.string.cs_workdir), path, { path = it }, stringResource(R.string.cs_workdir_hint), first = true, labelWidth = 64.dp) },
            confirmButton = {
                TextButton(onClick = {
                    editDir = false
                    change("workdir.set", buildJsonObject { put("id", chatId); put("workingDirectory", path.trim()) })
                }) { Text(stringResource(R.string.cs_save)) }
            },
            dismissButton = { TextButton(onClick = { editDir = false }) { Text(stringResource(R.string.cs_cancel)) } },
        )
    }
}
