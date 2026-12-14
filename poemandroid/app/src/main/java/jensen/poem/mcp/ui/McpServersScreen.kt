package jensen.poem.mcp.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.settings.McpServerConfig
import jensen.poem.settings.McpServerStore
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.PoemSwitch
import jensen.poem.ui.components.PageScaffold
import jensen.poem.ui.theme.PoemIcons
import kotlinx.coroutines.launch
import jensen.poem.memory.ui.Link

private enum class McpRoute { List, Catalog, Connect, Manage, Custom }

/** 设置 › MCP 服务器:连接外部 MCP server(outbound),和「连接电脑」的 inbound 设置分开。 */
@Composable
fun McpServersScreen(store: McpServerStore, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val connector = remember { McpConnectorState(store, store.catalog, scope) }
    var route by remember { mutableStateOf(McpRoute.List) }
    var editing by remember { mutableStateOf<McpServerConfig?>(null) }

    when (route) {
        McpRoute.List -> McpServerList(
            store = store,
            onBrowseCatalog = { route = McpRoute.Catalog },
            onCustomServer = { editing = null; route = McpRoute.Custom },
            onEdit = { editing = it; route = McpRoute.Manage },
            onBack = onBack,
        )
        McpRoute.Catalog -> McpCatalogScreen(
            catalog = store.catalog,
            onOpenPreset = { connector.openPreset(it); route = McpRoute.Connect },
            onCustomServer = { editing = null; route = McpRoute.Custom },
            onBack = { route = McpRoute.List },
        )
        McpRoute.Connect -> McpConnectScreen(
            connector = connector,
            onDone = { connector.close(); route = McpRoute.List },
            onBack = { connector.cancel(); route = McpRoute.Catalog },
        )
        McpRoute.Manage -> editing?.let { cfg ->
            McpServerManageScreen(
                store = store,
                connector = connector,
                config = cfg,
                onEdit = { route = McpRoute.Custom },
                onDeleted = { editing = null; route = McpRoute.List },
                onBack = { editing = null; route = McpRoute.List },
            )
        }
        McpRoute.Custom -> McpCustomServerScreen(
            store = store,
            initial = editing,
            onSaved = { route = if (editing == null) McpRoute.List else McpRoute.Manage },
            onBack = { route = if (editing == null) McpRoute.List else McpRoute.Manage },
        )
    }
}

@Composable
private fun McpServerList(
    store: McpServerStore,
    onBrowseCatalog: () -> Unit,
    onCustomServer: () -> Unit,
    onEdit: (McpServerConfig) -> Unit,
    onBack: () -> Unit,
) {
    val servers by store.servers.collectAsState()
    val health by store.health.collectAsState()
    var refreshing by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val logos = remember(context) { McpLogos.load(context) }

    PageScaffold(stringResource(R.string.mcp_servers_title), onBack) {
        if (servers.isEmpty()) {
            GroupCard {
                ListRow(PoemIcons.Link, stringResource(R.string.mcp_servers_empty), stringResource(R.string.mcp_servers_empty_sub), first = true)
            }
            Row(Modifier.padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                PoemButton(stringResource(R.string.mcp_catalog_browse), onBrowseCatalog, Modifier.weight(1f), size = ButtonSize.Medium)
                PoemButton(
                    stringResource(R.string.mcp_catalog_custom_server), onCustomServer, Modifier.weight(1f),
                    kind = ButtonKind.Secondary, size = ButtonSize.Medium,
                )
            }
        } else {
            GroupCard {
                servers.forEachIndexed { i, server ->
                    val state = health[server.id]
                    val address = if (server.transport == "stdio") server.command else server.url
                    val logo = server.presetId?.let { logos.logo(it) }
                    ListRow(
                        logo ?: PoemIcons.Link, server.name,
                        subtitle = (state?.let {
                            if (it.ok) stringResource(R.string.mcp_servers_status_ok, it.tools.size)
                            else stringResource(R.string.mcp_servers_status_fail, it.message.orEmpty())
                        } ?: address),
                        detail = state?.let { address },
                        first = i == 0,
                        brandTile = server.presetId?.let { logos.tile(it) },
                        onClick = { onEdit(server) },
                    ) {
                        PoemSwitch(server.enabled, { on -> store.setEnabled(server.id, on) })
                    }
                }
            }
            Row(Modifier.padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                PoemButton(stringResource(R.string.mcp_servers_add), onBrowseCatalog, size = ButtonSize.Small)
                PoemButton(
                    stringResource(if (refreshing) R.string.mcp_servers_testing else R.string.mcp_servers_refresh_all),
                    {
                        refreshing = true
                        scope.launch {
                            store.testAll()
                            refreshing = false
                        }
                    },
                    size = ButtonSize.Small,
                    enabled = !refreshing && servers.isNotEmpty(),
                )
            }
        }
        GroupLabel(stringResource(R.string.mcp_servers_help))
        Text(stringResource(R.string.mcp_servers_help_text), Modifier.padding(horizontal = 16.dp))
    }
}