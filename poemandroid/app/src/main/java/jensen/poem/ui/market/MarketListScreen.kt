package jensen.poem.ui.market

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import jensen.poem.R
import jensen.poem.i18n.trPlural
import jensen.poem.plugin.market.MarketPluginSummary
import jensen.poem.plugin.market.UpdateInfo
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.CapabilityTag
import jensen.poem.ui.components.EmptyNote
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.PageScaffold
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.SearchField
import jensen.poem.ui.components.SelectChip
import jensen.poem.ui.components.TagTone
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme

/**
 * 市场列表页。[installedIds] 是已装插件 id,有更新的由 `vm.list.updates` 给出。
 * 未配置地址时显示引导,不报错。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MarketListScreen(
    vm: MarketViewModel?,
    installedIds: Set<String>,
    onOpenSettings: () -> Unit,
    onOpenDetail: (String) -> Unit,
    onBack: () -> Unit,
) {
    PageScaffold(stringResource(R.string.market_title), onBack) {
        if (vm == null) {
            NotConfigured(onOpenSettings)
            return@PageScaffold
        }
        val state by vm.list.collectAsState()
        var updateSummary by remember { mutableStateOf<MarketViewModel.BatchResult?>(null) }
        var pendingBreaking by remember { mutableStateOf<UpdateInfo?>(null) }

        SearchField(
            value = state.query,
            onValueChange = vm::setQuery,
            placeholder = stringResource(R.string.market_search_hint),
            modifier = Modifier.padding(horizontal = 16.dp),
        )
        Spacer(Modifier.height(10.dp))
        FilterRow(state.type, onType = vm::setType)
        SortRow(state.sort, onSort = vm::setSort)
        Spacer(Modifier.height(8.dp))

        if (state.updates.isNotEmpty()) {
            GroupCard {
                Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        trPlural(R.plurals.market_updates_count, state.updates.size),
                        color = PoemTheme.colors.ink,
                        modifier = Modifier.weight(1f),
                    )
                    PoemButton(
                        stringResource(R.string.market_update_all),
                        { vm.updateAll { updateSummary = it } },
                        kind = ButtonKind.Tonal,
                        size = ButtonSize.Medium,
                    )
                }
                // 破坏性更新逐个确认,不随"全部更新"执行
                vm.breakingUpdates().forEachIndexed { i, u ->
                    ListRow(null, u.id, subtitle = stringResource(R.string.market_breaking_title), first = i == 0, onClick = { pendingBreaking = u })
                }
            }
        }

        updateSummary?.let { s ->
            AlertDialog(
                onDismissRequest = { updateSummary = null },
                title = { Text(stringResource(R.string.market_update_all)) },
                text = {
                    Text(stringResource(R.string.market_updates_summary, s.succeeded.size, s.failed.size, s.skippedBreaking.size))
                },
                confirmButton = { TextButton({ updateSummary = null }) { Text(stringResource(R.string.market_cancel)) } },
            )
        }
        pendingBreaking?.let { u ->
            AlertDialog(
                onDismissRequest = { pendingBreaking = null },
                title = { Text(stringResource(R.string.market_breaking_title)) },
                text = { Text(stringResource(R.string.market_breaking_body, u.id, u.installedVersion, u.latestVersion)) },
                confirmButton = {
                    TextButton({
                        pendingBreaking = null
                        vm.installPlugin(MarketPluginSummary(id = u.id, type = INSTALLABLE_TYPE), u.latestVersion)
                    }) { Text(stringResource(R.string.market_update)) }
                },
                dismissButton = { TextButton({ pendingBreaking = null }) { Text(stringResource(R.string.market_cancel)) } },
            )
        }

        when {
            state.loading && state.items.isEmpty() -> CenterNote { CircularProgressIndicator(Modifier.size(24.dp)) }
            state.failure != null && state.items.isEmpty() -> ErrorState(state.failure!!.text, onRetry = vm::refresh, onOpenSettings = onOpenSettings)
            state.items.isEmpty() -> EmptyNote(stringResource(R.string.market_empty) + "\n" + stringResource(R.string.market_empty_sub))
            // PageScaffold 本身已是可垂直滚动的 Column：这里不能再嵌 LazyColumn（无限高度会让 Compose 直接崩溃），
            // 所以用普通 Column 逐项渲染。每页只有 20 条（pageSize），不需要懒加载。
            else -> Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                state.items.forEach { item ->
                    key(item.id) {
                        PluginRow(
                            item = item,
                            installed = item.id in installedIds,
                            updateAvailable = state.updates.any { it.id == item.id },
                            onClick = { onOpenDetail(item.id) },
                        )
                    }
                }
                if (state.hasMore) {
                    PoemButton(
                        text = if (state.loadingMore) stringResource(R.string.market_loading_more) else stringResource(R.string.market_load_more),
                        onClick = vm::loadMore,
                        kind = ButtonKind.Tonal,
                        enabled = !state.loadingMore,
                        modifier = Modifier.fillMaxWidth().padding(16.dp),
                    )
                }
                // 没有可下拉的容器，刷新放成一个明确的按钮，避免“不可刷新”
                PoemButton(
                    text = if (state.refreshing) stringResource(R.string.market_loading_more) else stringResource(R.string.market_refresh),
                    onClick = vm::refresh,
                    kind = ButtonKind.Secondary,
                    enabled = !state.refreshing,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                )
            }
        }
    }
}

@Composable
private fun NotConfigured(onOpenSettings: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(stringResource(R.string.market_not_configured))
        Spacer(Modifier.height(6.dp))
        FooterNote(stringResource(R.string.market_not_configured_sub))
        PoemButton(stringResource(R.string.market_open_settings), onOpenSettings, Modifier.padding(top = 12.dp))
    }
}

@Composable
private fun FilterRow(selected: String?, onType: (String?) -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SelectChip(stringResource(R.string.market_filter_all), selected == null, { onType(null) }, small = true)
        MARKET_TYPES.forEach { t -> SelectChip(t, selected == t, { onType(t) }, small = true) }
    }
}

@Composable
private fun SortRow(selected: MarketSort, onSort: (MarketSort) -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SelectChip(stringResource(R.string.market_sort_default), selected == MarketSort.Default, { onSort(MarketSort.Default) }, small = true)
        SelectChip(stringResource(R.string.market_sort_downloads), selected == MarketSort.Downloads, { onSort(MarketSort.Downloads) }, small = true)
        SelectChip(stringResource(R.string.market_sort_rating), selected == MarketSort.Rating, { onSort(MarketSort.Rating) }, small = true)
        SelectChip(stringResource(R.string.market_sort_updated), selected == MarketSort.Updated, { onSort(MarketSort.Updated) }, small = true)
    }
}

@Composable
private fun CenterNote(content: @Composable () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) { content() }
}

@Composable
private fun ErrorState(message: String, onRetry: () -> Unit, onOpenSettings: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(message, color = PoemTheme.colors.bad)
        PoemButton(stringResource(R.string.market_retry), onRetry, Modifier.padding(top = 12.dp), kind = ButtonKind.Secondary)
        // 地址配错时用户需要能直接去改，不能被困在错误页里
        PoemButton(stringResource(R.string.market_open_settings), onOpenSettings, Modifier.padding(top = 8.dp), kind = ButtonKind.Text)
    }
}

@Composable
private fun PluginRow(item: MarketPluginSummary, installed: Boolean, updateAvailable: Boolean, onClick: () -> Unit) {
    val c = PoemTheme.colors
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        MarketIcon(item.iconUrl, 40.dp)
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(item.name, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                if (item.featured) CapabilityTag(stringResource(R.string.market_featured), TagTone.Accent)
                if (installed) {
                    CapabilityTag(
                        if (updateAvailable) stringResource(R.string.market_update_badge) else stringResource(R.string.market_installed),
                        TagTone.Accent,
                    )
                }
            }
            Text(item.summary, color = c.ink2, maxLines = 2, overflow = TextOverflow.Ellipsis, fontSize = 13.sp)
            Text(
                listOfNotNull(
                    ratingText(item.rating, item.reviewCount),
                    item.publisher.name.takeIf { it.isNotEmpty() },
                    item.latestVersion.takeIf { it.isNotEmpty() }?.let { stringResource(R.string.market_latest, it) },
                    trPlural(R.plurals.market_downloads_count, item.downloads.toInt()),
                ).joinToString(" · "),
                color = c.ink3,
                fontSize = 12.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}



/** 列表里的评分文字：没人评分时返回 null（不显示 0.0 ★ 误导人）。 */
internal fun ratingText(rating: Double, reviewCount: Long): String? =
    if (reviewCount <= 0 || rating <= 0.0) null else "★ " + String.format(java.util.Locale.US, "%.1f", rating) + " (" + reviewCount + ")"
