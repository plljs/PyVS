package jensen.poem.ui.market

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.i18n.tr
import jensen.poem.i18n.trPlural
import jensen.poem.plugin.market.MarketChangelogEntry
import jensen.poem.plugin.market.MarketPluginDetail
import jensen.poem.plugin.market.MarketPermission
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.CapabilityTag
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PageScaffold
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.MarkdownText
import jensen.poem.ui.components.TagTone
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType

/**
 * 只允许 https 链接用系统浏览器打开。非 https 直接拒绝并提示,不会交给其他协议。
 */
internal object MarketLinks {
    fun isWebLink(url: String?): Boolean = url != null && url.trim().startsWith("https://", ignoreCase = true)

    fun open(context: Context, url: String): Boolean {
        if (!isWebLink(url)) {
            Toast.makeText(context, context.getString(R.string.market_link_blocked), Toast.LENGTH_SHORT).show()
            return false
        }
        return try {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url.trim())).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            true
        } catch (_: Exception) {
            false
        }
    }
}

/** 权限风险等级 -> 显示文字和强调与否。未知等级按中等处理。 */
internal fun riskLabel(risk: String): Pair<String, Boolean> = when (risk.lowercase()) {
    "low" -> tr(R.string.market_risk_low) to false
    "high" -> tr(R.string.market_risk_high) to true
    else -> tr(R.string.market_risk_medium) to false
}

/** 详情页。[installed] 是本地已装记录的版本(没装为 null)。 */
@Composable
fun MarketDetailScreen(
    vm: MarketViewModel,
    port: MarketPort,
    id: String,
    installedVersion: String?,
    onRemove: (String) -> Unit,
    onBack: () -> Unit,
) {
    val context = LocalContext.current
    var detail by remember(id) { mutableStateOf<MarketPluginDetail?>(null) }
    var error by remember(id) { mutableStateOf<MarketFailure?>(null) }
    var loading by remember(id) { mutableStateOf(true) }
    var confirmPerms by remember(id) { mutableStateOf(false) }
    var confirmBreaking by remember(id) { mutableStateOf(false) }

    // 评分/评论提交成功后 +1，重新拉详情，顶部评分汇总随之更新（不显示整页加载态，避免闪烁）
    var detailTick by remember(id) { mutableStateOf(0) }
    LaunchedEffect(id, detailTick) {
        if (detailTick == 0) loading = true
        port.detail(id).onSuccess { detail = it; error = null }
            .onFailure { if (detail == null) error = MarketErrorCopy.from(it, MarketTexts) }
        loading = false
    }

    val installState by vm.install.collectAsState()
    val busy = (installState as? InstallState.Running)?.id == id

    PageScaffold(detail?.name ?: stringResource(R.string.market_title), onBack) {
        val d = detail
        when {
            loading -> Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                CircularProgressIndicator(Modifier.size(24.dp))
            }
            error != null && d == null -> Column(Modifier.fillMaxWidth().padding(24.dp)) {
                Text(error!!.text, color = PoemTheme.colors.bad)
            }
            // PageScaffold 已经是可滚动容器，这里不能再套 verticalScroll（无限高度会让 Compose 直接崩溃）
            d != null -> Column(Modifier.fillMaxWidth()) {
                Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    MarketIcon(d.iconUrl, 56.dp)
                    Column(Modifier.weight(1f)) {
                        Text(d.name, fontWeight = FontWeight.SemiBold)
                        Text(stringResource(R.string.market_publisher, d.publisher.name) + if (d.publisher.verified) " · " + stringResource(R.string.market_verified_publisher) else "")
                        Text(d.summary, color = PoemTheme.colors.ink2)
                    }
                }

                if (d.description.isNotBlank()) {
                    GroupLabel(stringResource(R.string.market_about))
                    Text(d.description, modifier = Modifier.padding(horizontal = 16.dp))
                }

                if (d.type != INSTALLABLE_TYPE) {
                    FooterNote(stringResource(R.string.market_unsupported_type))
                }

                GroupCard {
                    ListRow(null, stringResource(R.string.market_version, d.latestVersion), first = true)
                    d.license?.let { ListRow(null, stringResource(R.string.market_license, it)) }
                    d.compatibility.takeIf { !it.compatible }?.let {
                        ListRow(null, stringResource(R.string.market_compatibility), subtitle = it.reason ?: stringResource(R.string.market_incompatible), titleColor = PoemTheme.colors.bad)
                    }
                    d.homepageUrl?.takeIf { MarketLinks.isWebLink(it) }?.let { url ->
                        ListRow(null, stringResource(R.string.market_homepage), onClick = { MarketLinks.open(context, url) })
                    }
                    d.repositoryUrl?.takeIf { MarketLinks.isWebLink(it) }?.let { url ->
                        ListRow(null, stringResource(R.string.market_repository), onClick = { MarketLinks.open(context, url) })
                    }
                }

                if (d.permissions.isNotEmpty()) {
                    GroupLabel(stringResource(R.string.market_capabilities))
                    GroupCard {
                        d.permissions.forEachIndexed { i, p ->
                            val (label, high) = riskLabel(p.risk)
                            ListRow(null, p.name, subtitle = p.description.takeIf { it.isNotBlank() }, first = i == 0) {
                                CapabilityTag(label, if (high) TagTone.Accent else TagTone.Neutral)
                            }
                        }
                    }
                }

                if (d.changelog.isNotEmpty()) {
                    GroupLabel(stringResource(R.string.market_changelog))
                    // 已装旧版本时只显示比已装版本新的条目（升级前最关心“这次改了什么”）
                    changelogToShow(d.changelog, installedVersion).forEach { entry -> ChangelogEntryView(entry) }
                }

                val total = d.ratingDistribution.values.sum()
                if (total > 0) {
                    GroupLabel(stringResource(R.string.market_ratings))
                    Text(
                        "${String.format("%.1f", d.rating)} (${trPlural(R.plurals.market_review_count, d.reviewCount.toInt())})",
                        modifier = Modifier.padding(horizontal = 16.dp),
                    )
                }

                MarketReviewsSection(port, d.id, d.latestVersion, onChanged = { detailTick++ })

                val shots = d.extra?.let { screenshotUrls(it) }.orEmpty()
                if (shots.isNotEmpty()) {
                    GroupLabel(stringResource(R.string.market_screenshots))
                    LazyRow(contentPadding = PaddingValues(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(shots) { url -> MarketScreenshot(url) }
                    }
                }

                val gh = d.extra?.let { githubInfo(it) }
                if (gh != null) {
                    GroupLabel(stringResource(R.string.market_github))
                    Column(Modifier.padding(horizontal = 16.dp)) {
                        gh.stars?.let { stars -> Text(tr(R.string.market_github_stats, stars, gh.forks ?: 0, gh.syncedAt.orEmpty())) }
                        if (gh.stars == null && !gh.syncedAt.isNullOrBlank()) Text(tr(R.string.market_github_synced, gh.syncedAt))
                        gh.language?.let { Text(tr(R.string.market_github_language, it)) }
                        d.license?.takeIf { it.isNotBlank() }?.let { Text(tr(R.string.market_license, it)) }
                    }
                }

                Spacer(Modifier.height(12.dp))
                BottomActions(
                    detail = d,
                    installedVersion = installedVersion,
                    busy = busy,
                    installState = installState,
                    onInstall = {
                        val breaking = installedVersion != null &&
                            majorOf(d.latestVersion) != majorOf(installedVersion)
                        if (breaking) confirmBreaking = true else confirmPerms = true
                    },
                    onRemove = { onRemove(d.id) },
                    onCancel = vm::cancelInstall,
                )
                Spacer(Modifier.height(24.dp))
            }
        }
    }

    if (confirmPerms) {
        val d = detail
        if (d != null) {
            PermissionsDialog(
                name = d.name,
                permissions = d.permissions,
                onConfirm = {
                    confirmPerms = false
                    vm.installPlugin(d.toSummary(), d.latestVersion.takeIf { it.isNotBlank() })
                },
                onDismiss = { confirmPerms = false },
            )
        } else {
            confirmPerms = false
        }
    }
    if (confirmBreaking) {
        val d = detail
        if (d != null) {
            AlertDialog(
                onDismissRequest = { confirmBreaking = false },
                title = { Text(stringResource(R.string.market_breaking_title)) },
                text = { Text(stringResource(R.string.market_breaking_body, d.name, installedVersion.orEmpty(), d.latestVersion)) },
                confirmButton = {
                    TextButton({
                        confirmBreaking = false
                        vm.installPlugin(d.toSummary(), d.latestVersion)
                    }) { Text(stringResource(R.string.market_update)) }
                },
                dismissButton = { TextButton({ confirmBreaking = false }) { Text(stringResource(R.string.market_cancel)) } },
            )
        } else {
            confirmBreaking = false
        }
    }
}

@Composable
private fun BottomActions(
    detail: MarketPluginDetail,
    installedVersion: String?,
    busy: Boolean,
    installState: InstallState,
    onInstall: () -> Unit,
    onRemove: () -> Unit,
    onCancel: () -> Unit,
) {
    val installable = detail.type == INSTALLABLE_TYPE && detail.compatibility.compatible
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (busy) {
            val stage = (installState as InstallState.Running).stage
            Text(stageText(stage))
            PoemButton(stringResource(R.string.market_cancel), onCancel, kind = ButtonKind.Secondary)
        } else {
            when {
                installedVersion == null -> PoemButton(
                    stringResource(R.string.market_install),
                    onInstall,
                    enabled = installable,
                )
                MarketViewModel.hasUpdate(installedVersion, detail.latestVersion) && installable -> PoemButton(
                    stringResource(R.string.market_update),
                    onInstall,
                )
                else -> PoemButton(stringResource(R.string.market_installed), {}, enabled = false)
            }
            if (installedVersion != null) {
                PoemButton(stringResource(R.string.market_uninstall), onRemove, kind = ButtonKind.Secondary)
            }
        }
        if (installState is InstallState.Failed && installState.id == detail.id) {
            Text(installState.failure.text, color = PoemTheme.colors.bad)
        }
    }
}

@Composable
private fun stageText(stage: InstallStage): String = stringResource(
    when (stage) {
        InstallStage.FetchInfo -> R.string.market_stage_fetch
        InstallStage.Download -> R.string.market_stage_download
        InstallStage.Verify -> R.string.market_stage_verify
        InstallStage.Install -> R.string.market_stage_install
        InstallStage.Done -> R.string.market_installed
    },
)

/** 安装前的权限确认。高风险权限醒目标出;没有权限时也要确认一次。 */
@Composable
private fun PermissionsDialog(name: String, permissions: List<MarketPermission>, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.market_permissions_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(stringResource(R.string.market_permissions_body, name))
                if (permissions.isEmpty()) {
                    Text(stringResource(R.string.market_permissions_none))
                } else {
                    permissions.forEach { p ->
                        val (label, high) = riskLabel(p.risk)
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(p.name, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                            CapabilityTag(label, if (high) TagTone.Accent else TagTone.Neutral)
                        }
                        if (p.description.isNotBlank()) Text(p.description, color = PoemTheme.colors.ink2)
                    }
                }
            }
        },
        confirmButton = { TextButton(onConfirm) { Text(stringResource(R.string.market_confirm_install)) } },
        dismissButton = { TextButton(onDismiss) { Text(stringResource(R.string.market_cancel)) } },
    )
}

/** 详情 `extra.github` 里客户端显示的字段。同步时间原样显示服务端给的 ISO 字符串(不在客户端换算时区)。 */
internal data class GithubInfo(val stars: Int?, val forks: Int?, val language: String?, val syncedAt: String?)

private fun JsonElement.primitiveContent(key: String): String? =
    ((this as? JsonObject)?.get(key) as? JsonPrimitive)?.takeIf { it !is JsonNull }?.content?.takeIf { it.isNotBlank() }

/** 没有 github 字段(或不是对象)时返回 null;其余字段缺失则为 null。 */
internal fun githubInfo(extra: JsonElement): GithubInfo? {
    val gh = (extra as? JsonObject)?.get("github") as? JsonObject ?: return null
    return GithubInfo(
        stars = gh.primitiveContent("stars")?.toIntOrNull(),
        forks = gh.primitiveContent("forks")?.toIntOrNull(),
        language = gh.primitiveContent("language"),
        syncedAt = gh.primitiveContent("synced_at"),
    )
}

/** 详情 `extra.screenshots` 里的截图地址:只留 https,去重,最多 [MAX_SCREENSHOTS] 张。 */
internal fun screenshotUrls(extra: JsonElement): List<String> {
    val arr = (extra as? JsonObject)?.get("screenshots") as? JsonArray ?: return emptyList()
    return arr.mapNotNull { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content?.trim() }
        .filter { MarketImages.isAllowed(it) }
        .distinct()
        .take(MAX_SCREENSHOTS)
}

internal const val MAX_SCREENSHOTS = 12

/** 主版本号(与核心 `MarketRepository` 里的判断一致)。 */
internal fun majorOf(version: String): String = version.substringBefore('.')

/** 详情转成列表摘要,安装入口只需要 id 和 type。 */
private fun MarketPluginDetail.toSummary() = jensen.poem.plugin.market.MarketPluginSummary(
    id = id,
    slug = slug,
    name = name,
    summary = summary,
    type = type,
    latestVersion = latestVersion,
    compatible = compatibility.compatible,
)

/**
 * 详情页要显示的更新日志条目（服务端已按新到旧排好）。
 * - 已装旧版本：只显示比已装版本新的条目，最多 10 条；
 * - 没装、已是最新或版本号不合法：显示最近 5 条，不会因为脏数据漏显示。
 */
internal fun changelogToShow(all: List<MarketChangelogEntry>, installedVersion: String?): List<MarketChangelogEntry> {
    if (installedVersion != null && jensen.poem.plugin.SemVer.isValid(installedVersion)) {
        val newer = all.filter {
            jensen.poem.plugin.SemVer.isValid(it.version) && jensen.poem.plugin.SemVer.compare(it.version, installedVersion) > 0
        }
        if (newer.isNotEmpty()) return newer.take(10)
    }
    return all.take(5)
}

@Composable
private fun ChangelogEntryView(entry: MarketChangelogEntry) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(entry.version, fontWeight = FontWeight.SemiBold)
            if (entry.breaking) CapabilityTag(stringResource(R.string.market_breaking_tag), TagTone.Accent)
            if (entry.prerelease) CapabilityTag(stringResource(R.string.market_prerelease_tag))
            entry.publishedAt?.take(10)?.takeIf { it.isNotBlank() }?.let { Text(it, color = PoemTheme.colors.ink3) }
        }
        if (entry.content.isNotBlank()) {
            MarkdownText(entry.content, PoemType.Caption.copy(color = PoemTheme.colors.ink2))
        } else {
            Text(stringResource(R.string.market_changelog_empty), color = PoemTheme.colors.ink3)
        }
    }
}
