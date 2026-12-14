package jensen.poem.ui

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import jensen.poem.R
import jensen.poem.ui.components.ActionSheet
import jensen.poem.ui.components.SheetAction

/**
 * 聊天文字里的链接怎么处理:网址/邮件/电话交给系统打开(浏览器、邮件、拨号),
 * 文件路径和本地链接不当网页打开,只复制;长按链接弹出"打开 / 复制链接 / 分享"。
 * 用系统浏览器而不是应用内浏览器:应用内的浏览器页是给智能体操作网页用的,
 * 带着登录态和自动化,不该拿来随手点开聊天里的陌生链接。
 */
object LinkActions {
    /**
     * 本地文件链接的处理器:电脑会话页设置它(向电脑取文件内容并用代码框显示),返回 true 表示已处理。
     * 没设置(手机自己的聊天)或返回 false 时,保持原来的行为:只复制路径。
     */
    @Volatile var fileOpener: ((String) -> Boolean)? = null

    fun open(context: Context, url: String) {
        if (LinkKinds.classify(url) == LinkKind.Local && fileOpener?.invoke(url.trim()) == true) return
        when (LinkKinds.classify(url)) {
            LinkKind.Web, LinkKind.Mail, LinkKind.Tel -> try {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url.trim())).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            } catch (e: ActivityNotFoundException) {
                Toast.makeText(context, context.getString(R.string.no_app_for_link), Toast.LENGTH_SHORT).show()
            }
            LinkKind.Local, LinkKind.Other -> copy(context, url)
        }
    }

    fun copy(context: Context, text: String) {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        clipboard.setPrimaryClip(ClipData.newPlainText("link", text))
        Toast.makeText(context, context.getString(R.string.chat_copied), Toast.LENGTH_SHORT).show()
    }

    fun share(context: Context, text: String) {
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
        try {
            context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (e: ActivityNotFoundException) {
            Toast.makeText(context, context.getString(R.string.no_app_for_link), Toast.LENGTH_SHORT).show()
        }
    }
}

/** 长按链接的底部菜单。 */
@Composable
fun LinkSheet(url: String, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val openLabel = stringResource(R.string.chat_open)
    val copyLabel = stringResource(R.string.browser_copy_link)
    val shareLabel = stringResource(R.string.share)
    val actions = remember(url, openLabel, copyLabel, shareLabel) {
        val openable = LinkKinds.classify(url).let { it == LinkKind.Web || it == LinkKind.Mail || it == LinkKind.Tel }
        buildList {
            if (openable) add(SheetAction(openLabel) { LinkActions.open(context, url) })
            add(SheetAction(copyLabel) { LinkActions.copy(context, url) })
            if (openable) add(SheetAction(shareLabel) { LinkActions.share(context, url) })
        }
    }
    ActionSheet(url, actions, onDismiss)
}

/**
 * 带链接的文字:点链接按 [LinkActions.open] 处理(经 LocalUriHandler),长按链接弹出 [LinkSheet]。
 * 长按只认落在链接上的手指,其余位置不拦截。
 */
@Composable
fun LinkedText(text: androidx.compose.ui.text.AnnotatedString, style: androidx.compose.ui.text.TextStyle, modifier: Modifier = Modifier, color: androidx.compose.ui.graphics.Color = androidx.compose.ui.graphics.Color.Unspecified) {
    var sheet by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<String?>(null) }
    var layout by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf<androidx.compose.ui.text.TextLayoutResult?>(null) }
    val hasLinks = remember(text) { text.getLinkAnnotations(0, text.length).isNotEmpty() }
    val context = LocalContext.current
    val handler = remember(context) { object : androidx.compose.ui.platform.UriHandler { override fun openUri(uri: String) = LinkActions.open(context, uri) } }
    androidx.compose.runtime.CompositionLocalProvider(androidx.compose.ui.platform.LocalUriHandler provides handler) {
    androidx.compose.material3.Text(
        text,
        if (!hasLinks) modifier else modifier.pointerInput(text) {
            detectTapGestures(onLongPress = { pos ->
                val l = layout ?: return@detectTapGestures
                val offset = l.getOffsetForPosition(pos)
                val link = text.getLinkAnnotations(offset, (offset + 1).coerceAtMost(text.length)).firstOrNull()?.item as? androidx.compose.ui.text.LinkAnnotation.Url
                if (link != null) sheet = link.url
            })
        },
        style = style, color = color, onTextLayout = { layout = it },
    )
    }
    sheet?.let { LinkSheet(it) { sheet = null } }
}
