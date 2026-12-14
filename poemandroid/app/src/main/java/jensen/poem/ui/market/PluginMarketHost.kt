package jensen.poem.ui.market

import androidx.activity.compose.BackHandler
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import jensen.poem.PoemApp
import jensen.poem.R
import jensen.poem.plugin.PluginRegistry
import jensen.poem.ui.theme.PoemTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/**
 * 市场页的宿主:持有 [MarketViewModel],在列表、详情、设置之间切换。
 * 地址未配置时列表页显示引导;设置页随时可进。
 *
 * 市场实例按地址 [MarketConfig] 建一次(`remember(baseUrl)`),地址变了才重建。旋转不会重建 Activity。
 */
@Composable
fun PluginMarketHost(registry: PluginRegistry, onBack: () -> Unit) {
    val app = LocalContext.current.applicationContext as PoemApp
    val scope = rememberCoroutineScope()
    val installed by registry.plugins.collectAsState()

    var page by rememberSaveable { mutableStateOf(MarketPage.List) }
    var detailId by rememberSaveable { mutableStateOf<String?>(null) }
    var batchSummary by remember { mutableStateOf<MarketViewModel.BatchResult?>(null) }
    var baseUrl by rememberSaveable { mutableStateOf(app.marketSettings.get().baseUrl) }

    val vm = remember(baseUrl) {
        app.marketRepository()?.let { repo ->
            MarketViewModel(
                port = RepositoryMarketPort(repo),
                texts = MarketTexts,
                scope = scope,
                installed = { registry.plugins.value },
                onInstalled = { registry.install(it) },
            )
        }
    }

    BackHandler {
        when (page) {
            MarketPage.Detail, MarketPage.Settings -> page = MarketPage.List
            MarketPage.List -> onBack()
        }
    }

    LaunchedEffect(vm) {
        vm?.onEnter()
    }

    when (page) {
        MarketPage.Settings -> MarketSettingsScreen(
            settings = app.marketSettings,
            onBack = {
                baseUrl = app.marketSettings.get().baseUrl
                page = MarketPage.List
            },
        )
        MarketPage.Detail -> {
            val id = detailId
            if (vm != null && id != null) {
                MarketDetailScreen(
                    vm = vm,
                    port = vm.port,
                    id = id,
                    installedVersion = installed.firstOrNull { it.id == id }?.version,
                    onRemove = { pluginId -> scope.launch(Dispatchers.IO) { registry.uninstall(pluginId) } },
                    onBack = { page = MarketPage.List },
                )
            } else {
                page = MarketPage.List
            }
        }
        MarketPage.List -> MarketListScreen(
            vm = vm,
            installedIds = installed.map { it.id }.toSet(),
            onOpenSettings = { page = MarketPage.Settings },
            onOpenDetail = { detailId = it; page = MarketPage.Detail },
            onBack = onBack,
        )
    }

    batchSummary?.let { s ->
        AlertDialog(
            onDismissRequest = { batchSummary = null },
            title = { Text(stringResource(R.string.market_update_all)) },
            text = {
                Text(
                    stringResource(R.string.market_updates_summary, s.succeeded.size, s.failed.size, s.skippedBreaking.size),
                    color = PoemTheme.colors.ink,
                )
            },
            confirmButton = { TextButton({ batchSummary = null }) { Text(stringResource(R.string.market_cancel)) } },
        )
    }
}

private enum class MarketPage { List, Detail, Settings }
