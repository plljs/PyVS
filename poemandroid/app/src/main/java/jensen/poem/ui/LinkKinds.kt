package jensen.poem.ui

/** 聊天文字里的链接种类:决定点击时是打开、拨号还是只复制。纯逻辑,不依赖 Android。 */
enum class LinkKind { Web, Mail, Tel, Local, Other }

object LinkKinds {
    private val SCHEMED = Regex("^([A-Za-z][A-Za-z0-9+.-]*):")
    private val WINDOWS_PATH = Regex("^[A-Za-z]:[\\\\/]")
    private val BARE_URL = Regex("https?://[^\\s<>\"'`\\u3000-\\u303F\\uFF00-\\uFFEF\\u4E00-\\u9FFF]+", RegexOption.IGNORE_CASE)
    private const val TRAILING = ".,;:!?'\"。,;:!?、…"
    private val CLOSERS = mapOf(')' to '(', ']' to '[', '}' to '{', '）' to '（', '】' to '【', '》' to '《', '」' to '「')

    fun classify(raw: String): LinkKind {
        val url = raw.trim()
        if (url.isEmpty()) return LinkKind.Other
        if (WINDOWS_PATH.containsMatchIn(url) || url.startsWith("\\\\") || url.startsWith("/") || url.startsWith("~/") || url.startsWith("./") || url.startsWith("../")) return LinkKind.Local
        val scheme = SCHEMED.find(url)?.groupValues?.get(1)?.lowercase() ?: return LinkKind.Other
        return when (scheme) {
            "http", "https" -> LinkKind.Web
            "mailto" -> LinkKind.Mail
            "tel" -> LinkKind.Tel
            "file", "content" -> LinkKind.Local
            else -> LinkKind.Other
        }
    }

    /** 文字里没写成 Markdown 的 http(s) 网址的位置(去掉句末标点和多余的右括号)。 */
    fun findUrls(text: String): List<IntRange> {
        val out = ArrayList<IntRange>()
        for (m in BARE_URL.findAll(text)) {
            var end = m.range.last + 1
            while (end > m.range.first) {
                val ch = text[end - 1]
                val unbalanced = CLOSERS[ch]?.let { open ->
                    val s = text.substring(m.range.first, end)
                    s.count { it == ch } > s.count { it == open }
                } ?: false
                if (ch in TRAILING || unbalanced) end-- else break
            }
            // 只剩 "http://" 之类没有主机的不算
            val body = text.substring(m.range.first, end)
            if (body.substringAfter("://").isNotEmpty()) out += m.range.first until end
        }
        return out
    }

    /** 代码块超过这么多行就默认折叠。 */
    const val COLLAPSE_LINES = 16
    /** 折叠时露出的行数。 */
    const val PREVIEW_LINES = 8

    fun lineCount(code: String): Int = if (code.isEmpty()) 0 else code.count { it == '\n' } + 1

    fun collapsible(code: String): Boolean = lineCount(code) > COLLAPSE_LINES

    /** 折叠时显示的开头几行。 */
    fun preview(code: String): String = code.lineSequence().take(PREVIEW_LINES).joinToString("\n")
}

/** 把文字里没写成 Markdown 的网址做成可点的链接(回答、工具输出、思考过程用)。 */
object Linkify {
    /** 已有链接的范围不动,其余位置的 http(s) 网址加上链接。没有要加的就原样返回。 */
    fun auto(text: androidx.compose.ui.text.AnnotatedString, link: androidx.compose.ui.text.TextLinkStyles): androidx.compose.ui.text.AnnotatedString {
        val existing = text.getLinkAnnotations(0, text.length)
        val urls = LinkKinds.findUrls(text.text).filter { r -> existing.none { it.start <= r.last && r.first < it.end } }
        if (urls.isEmpty()) return text
        return androidx.compose.ui.text.buildAnnotatedString {
            append(text)
            for (r in urls) addLink(androidx.compose.ui.text.LinkAnnotation.Url(text.text.substring(r.first, r.last + 1), link), r.first, r.last + 1)
        }
    }

    fun annotate(text: String, link: androidx.compose.ui.text.TextLinkStyles): androidx.compose.ui.text.AnnotatedString =
        auto(androidx.compose.ui.text.AnnotatedString(text), link)
}
