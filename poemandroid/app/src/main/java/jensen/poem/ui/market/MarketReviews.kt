package jensen.poem.ui.market

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.plugin.market.MarketComment
import jensen.poem.plugin.market.MarketErrors
import jensen.poem.plugin.market.MarketException
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.FieldBox
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.theme.PoemTheme
import kotlinx.coroutines.launch

/** 评论与评分提交的上限与服务端一致（review_md ≤ 2000）。 */
internal const val REVIEW_LIMIT = 2000

/** 评论区的状态：纯逻辑，便于单元测试，不依赖 Compose。 */
internal data class ReviewFormState(
    val rating: Int = 0,
    val text: String = "",
) {
    /** 没选星时不能提交评分；只写文字则作为评论提交。 */
    val canRate: Boolean get() = rating in 1..5
    val canComment: Boolean get() = text.trim().isNotEmpty() && text.length <= REVIEW_LIMIT
}

/** 失败原因 -> 界面文案资源。未登录给“请先登录”，限流给“稍后再试”，其余通用。 */
internal fun reviewErrorRes(error: Throwable): Int = when ((error as? MarketException)?.code) {
    MarketErrors.LOGIN_REQUIRED, "unauthorized", "http_401" -> R.string.market_review_login_required
    MarketErrors.RATE_LIMITED, "http_429" -> R.string.market_review_rate_limited
    MarketErrors.NETWORK -> R.string.market_review_network
    else -> R.string.market_review_failed
}

/** 星级选择：点击第 n 颗设为 n 星，再点同一颗取消。 */
@Composable
private fun StarPicker(rating: Int, onChange: (Int) -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        for (n in 1..5) {
            Text(
                if (n <= rating) "★" else "☆",
                color = if (n <= rating) PoemTheme.colors.accent else PoemTheme.colors.ink3,
                modifier = Modifier.clickable { onChange(if (rating == n) 0 else n) }.padding(horizontal = 2.dp, vertical = 4.dp),
            )
        }
    }
}

/** 评论区：列表、点赞、举报、提交评分/评论。写操作失败时在区域内显示原因，不吞错误。 */
@Composable
internal fun MarketReviewsSection(port: MarketPort, id: String, latestVersion: String, onChanged: () -> Unit = {}) {
    val scope = rememberCoroutineScope()
    var comments by remember(id) { mutableStateOf<List<MarketComment>>(emptyList()) }
    var loadFailed by remember(id) { mutableStateOf(false) }
    var form by remember(id) { mutableStateOf(ReviewFormState()) }
    var busy by remember(id) { mutableStateOf(false) }
    var message by remember(id) { mutableStateOf<Pair<Boolean, Int>?>(null) }
    var reportTarget by remember(id) { mutableStateOf<MarketComment?>(null) }
    var reloadTick by remember(id) { mutableStateOf(0) }
    val canWrite = remember(id, reloadTick) { port.canWrite() }

    LaunchedEffect(id, reloadTick) {
        port.comments(id).onSuccess { comments = it; loadFailed = false }.onFailure { loadFailed = true }
    }

    fun run(okRes: Int, block: suspend () -> Result<Unit>, onOk: () -> Unit = {}) {
        if (busy) return
        busy = true
        message = null
        scope.launch {
            block().onSuccess { message = true to okRes; onOk(); reloadTick++; onChanged() }
                .onFailure { message = false to reviewErrorRes(it) }
            busy = false
        }
    }

    GroupLabel(stringResource(R.string.market_reviews))
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (canWrite) {
            StarPicker(form.rating) { form = form.copy(rating = it) }
            FieldBox(
                label = stringResource(R.string.market_review_label),
                value = form.text,
                onChange = { form = form.copy(text = it.take(REVIEW_LIMIT)) },
                placeholder = stringResource(R.string.market_review_placeholder),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                PoemButton(
                    stringResource(R.string.market_review_submit_rating),
                    onClick = {
                        run(R.string.market_review_thanks, { port.rate(id, form.rating, form.text.trim().ifEmpty { null }, latestVersion) }) {
                            form = ReviewFormState()
                        }
                    },
                    size = ButtonSize.Small,
                    enabled = form.canRate && !busy,
                )
                PoemButton(
                    stringResource(R.string.market_review_submit_comment),
                    onClick = {
                        run(R.string.market_review_thanks, { port.comment(id, form.text) }) { form = form.copy(text = "") }
                    },
                    kind = ButtonKind.Secondary,
                    size = ButtonSize.Small,
                    enabled = form.canComment && !busy,
                )
            }
        } else {
            FooterNote(stringResource(R.string.market_review_login_required))
        }
        message?.let { (ok, res) ->
            Text(stringResource(res), color = if (ok) PoemTheme.colors.ok else PoemTheme.colors.bad)
        }
        when {
            loadFailed -> Text(stringResource(R.string.market_review_load_failed), color = PoemTheme.colors.bad)
            comments.isEmpty() -> FooterNote(stringResource(R.string.market_review_empty))
            else -> comments.forEach { c ->
                CommentRow(
                    c,
                    canWrite = canWrite && !busy,
                    onLike = { run(R.string.market_review_liked, { port.like(c.id) }) },
                    onReport = { reportTarget = c },
                )
                c.replies.forEach { r ->
                    Column(Modifier.padding(start = 16.dp)) {
                        CommentRow(r, canWrite = canWrite && !busy, onLike = { run(R.string.market_review_liked, { port.like(r.id) }) }, onReport = { reportTarget = r })
                    }
                }
            }
        }
    }

    reportTarget?.let { target ->
        AlertDialog(
            onDismissRequest = { reportTarget = null },
            title = { Text(stringResource(R.string.market_review_report_title)) },
            text = { Text(stringResource(R.string.market_review_report_body)) },
            confirmButton = {
                TextButton(onClick = {
                    reportTarget = null
                    run(R.string.market_review_reported, { port.report(target.id, null) })
                }) { Text(stringResource(R.string.market_review_report)) }
            },
            dismissButton = { TextButton(onClick = { reportTarget = null }) { Text(stringResource(R.string.market_review_cancel)) } },
        )
    }
}

@Composable
private fun CommentRow(c: MarketComment, canWrite: Boolean, onLike: () -> Unit, onReport: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(c.authorName.ifBlank { "—" }, fontWeight = FontWeight.SemiBold)
            c.rating?.takeIf { it in 1..5 }?.let { Text("★".repeat(it), color = PoemTheme.colors.accent) }
            Text(c.createdAt.take(10), color = PoemTheme.colors.ink3)
        }
        Text(c.text)
        if (canWrite) {
            Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                Text(stringResource(R.string.market_review_like), color = PoemTheme.colors.accent, modifier = Modifier.clickable(onClick = onLike))
                Text(stringResource(R.string.market_review_report), color = PoemTheme.colors.ink3, modifier = Modifier.clickable(onClick = onReport))
            }
        }
    }
}
