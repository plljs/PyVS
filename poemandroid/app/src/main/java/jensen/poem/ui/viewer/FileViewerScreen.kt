package jensen.poem.ui.viewer

import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.graphics.pdf.PdfRenderer
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.webkit.WebView
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import jensen.poem.R
import jensen.poem.ui.FindHighlight
import jensen.poem.ui.LocalFindHighlight
import jensen.poem.ui.MarkdownBlock
import jensen.poem.ui.MarkdownDocument
import jensen.poem.ui.components.BarIconButton
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.PageBackground
import jensen.poem.ui.components.TopBar
import jensen.poem.ui.theme.PoemColors
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemShapes
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.math.roundToInt

/** 文本类和 Markdown 最多读这么多字节,再多只显示前面一部分。 */
private const val TEXT_CAP = 1 shl 20

/** 图片解码的最长边,超过就按比例缩小,免得大图占满内存。 */
private const val IMAGE_MAX_SIDE = 4096

/** 每段文本的行数:长文本分段放进懒加载列表,只排看得见的几段。 */
private const val LINES_PER_CHUNK = 200

/** 跳到命中处时上面留一点空,好看见上下文。 */
private val FindTopMargin = 8.dp

private val MonoText = PoemType.Hint.copy(fontFamily = FontFamily.Monospace)

/** 读进来的内容;PDF 不在这里,它按页现读现画。 */
private sealed interface Loaded {
    data class Text(val text: String, val truncated: Boolean) : Loaded
    data class Html(val html: String) : Loaded
    class Picture(val bitmap: Bitmap) : Loaded
}

/**
 * 文件查看页:顶栏是返回、文件名和「分享」「用其他应用打开」;下面按 [kind] 显示内容。
 * 文本和 Markdown 还能在页内查找、一键复制全文,入口在顶栏。
 * [kind] 为 null(这里不认识的类型)时只说一句,并给「用其他应用打开」。
 */
@Composable
fun FileViewerScreen(uri: Uri, name: String, kind: ViewerKind?, onBack: () -> Unit) {
    val context = LocalContext.current
    val focus = LocalFocusManager.current
    val openElsewhere = { FileViewer.openElsewhere(context, uri, name) }
    val find = remember { FindState() }
    val closeFind = {
        find.close()
        focus.clearFocus()
    }
    // 查找开着时,返回键先收起查找条,而不是退出查看页
    BackHandler(enabled = find.active, onBack = closeFind)

    // PDF 走自己的加载器;其余类型在这里读好,顶栏的搜索、复制才知道有没有内容可用
    val loaded by produceState<Result<Loaded>?>(null, uri, kind) {
        if (kind == null || kind == ViewerKind.Pdf) return@produceState
        value = withContext(Dispatchers.IO) { runCatching { load(context, uri, kind) } }
    }
    val content = loaded?.getOrNull() as? Loaded.Text
    val text = content?.text?.takeIf { it.isNotEmpty() }
    val truncated = content?.truncated == true

    PageBackground {
        Column(Modifier.fillMaxSize().imePadding()) {
            TopBar(name, PoemIcons.Back, onBack, stringResource(R.string.back), right = {
                if (text != null) {
                    BarIconButton(PoemIcons.Search, stringResource(R.string.viewer_find), {
                        if (find.active) closeFind() else find.open()
                    })
                    BarIconButton(PoemIcons.Copy, stringResource(R.string.viewer_copy), { copyText(context, name, text, truncated) })
                }
                BarIconButton(PoemIcons.Share, stringResource(R.string.share), { FileViewer.share(context, uri, name) })
                BarIconButton(PoemIcons.External, stringResource(R.string.viewer_open_elsewhere), openElsewhere)
            })
            if (find.active && text != null) {
                ViewerFindBar(find, onQuery = find::updateQuery, onClose = closeFind)
            }
            Box(Modifier.weight(1f).fillMaxWidth().clipToBounds()) {
                val result = loaded
                when (kind) {
                    null -> Failure(stringResource(R.string.viewer_unsupported), openElsewhere, Modifier.testTag("viewer.unsupported"))
                    ViewerKind.Pdf -> PdfView(uri, openElsewhere)
                    else -> when {
                        result == null -> Loading()
                        result.isFailure -> Failure(stringResource(R.string.viewer_read_error), openElsewhere)
                        else -> when (val l = result.getOrThrow()) {
                            is Loaded.Html -> HtmlView(l.html)
                            is Loaded.Picture -> PictureView(l.bitmap)
                            is Loaded.Text -> if (kind == ViewerKind.Markdown) MarkdownView(l, find) else PlainTextView(l, find)
                        }
                    }
                }
            }
        }
    }
}

private fun load(context: Context, uri: Uri, kind: ViewerKind): Loaded = when (kind) {
    ViewerKind.Html -> Loaded.Html(open(context, uri).use { it.readBytes() }.toString(Charsets.UTF_8))
    ViewerKind.Image -> Loaded.Picture(
        ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { decoder, info, _ ->
            val longest = maxOf(info.size.width, info.size.height)
            if (longest > IMAGE_MAX_SIDE) {
                val f = IMAGE_MAX_SIDE.toFloat() / longest
                decoder.setTargetSize((info.size.width * f).roundToInt().coerceAtLeast(1), (info.size.height * f).roundToInt().coerceAtLeast(1))
            }
        },
    )
    else -> {
        // 多读一个字节,用来判断是不是被截断了;截在多字节字符中间时解码会换成替代符,不影响前面的内容
        val bytes = open(context, uri).use { input ->
            val buf = ByteArray(TEXT_CAP + 1)
            var n = 0
            while (n < buf.size) {
                val r = input.read(buf, n, buf.size - n)
                if (r < 0) break
                n += r
            }
            buf.copyOf(n)
        }
        val truncated = bytes.size > TEXT_CAP
        val text = String(bytes, 0, minOf(bytes.size, TEXT_CAP), Charsets.UTF_8).removePrefix("\uFEFF")
        Loaded.Text(text, truncated)
    }
}

private fun open(context: Context, uri: Uri) =
    context.contentResolver.openInputStream(uri) ?: error("打不开 $uri")

/** 把文本放进剪贴板;太长放不下时说一声,别假装复制成功;文件只读到一部分时也照实说。 */
private fun copyText(context: Context, name: String, text: String, truncated: Boolean) {
    val copied = runCatching {
        context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText(name, text))
    }.isSuccess
    val message = when {
        !copied -> R.string.viewer_copy_failed
        truncated -> R.string.viewer_copied_part
        else -> R.string.viewer_copied
    }
    Toast.makeText(context, context.getString(message), Toast.LENGTH_SHORT).show()
}

// ---------- 查找条 ----------

/** 页内查找条:输入后自动搜,显示第几处/共几处,上一个、下一个、关闭。 */
@Composable
private fun ViewerFindBar(find: FindState, onQuery: (String) -> Unit, onClose: () -> Unit) {
    val c = PoemTheme.colors
    val focusManager = LocalFocusManager.current
    var text by remember { mutableStateOf(find.query) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    LaunchedEffect(text) {
        delay(200)
        onQuery(text)
    }
    Row(
        Modifier.fillMaxWidth().background(c.surface).padding(horizontal = 8.dp, vertical = 6.dp).testTag("viewer-find"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            Modifier.weight(1f).height(40.dp).background(c.fill, PoemShapes.Pill).padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(PoemIcons.Search, null, Modifier.size(16.dp), tint = c.ink3)
            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                if (text.isEmpty()) {
                    Text(stringResource(R.string.viewer_find_hint), style = PoemType.Body, color = c.ink3, maxLines = 1)
                }
                BasicTextField(
                    text, { text = it },
                    Modifier.fillMaxWidth().padding(horizontal = 8.dp).focusRequester(focus).testTag("viewer-find-input"),
                    singleLine = true,
                    textStyle = PoemType.Body.copy(color = c.ink),
                    cursorBrush = SolidColor(c.accent),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { focusManager.clearFocus() }),
                )
            }
        }
        val count = when {
            find.query.isEmpty() -> ""
            find.count == 0 -> stringResource(R.string.viewer_find_no_matches)
            find.more -> "${find.index + 1}/${find.count}+"
            else -> "${find.index + 1}/${find.count}"
        }
        if (count.isNotEmpty()) {
            Text(
                count, style = PoemType.Hint, color = c.ink3, maxLines = 1,
                modifier = Modifier.padding(horizontal = 2.dp).testTag("viewer-find-count"),
            )
        }
        FindAction(PoemIcons.Back, stringResource(R.string.viewer_find_prev), "viewer-find-prev", find::prev)
        FindAction(PoemIcons.Forward, stringResource(R.string.viewer_find_next), "viewer-find-next", find::next)
        FindAction(PoemIcons.Close, stringResource(R.string.viewer_find_close), "viewer-find-close", onClose)
    }
}

@Composable
private fun FindAction(icon: ImageVector, label: String, tag: String, onClick: () -> Unit) {
    Box(
        Modifier.size(36.dp).clip(CircleShape).clickable(role = Role.Button, onClickLabel = label, onClick = onClick).testTag(tag),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, label, Modifier.size(17.dp), tint = PoemTheme.colors.ink3) }
}

/** 命中处的底色:当前那一处用实色,其余淡一点。 */
private fun findColors(c: PoemColors): Pair<Color, Color> =
    c.warnSolid.copy(alpha = if (c.isDark) 0.45f else 0.32f) to c.warnSolid

// ---------- 各类内容 ----------

/**
 * Markdown:按块懒加载(大文件不再一次排完),用和对话里同一个解析器和块样式。
 * 查找时命中处标色,「下一处」滚到命中所在的块。
 */
@Composable
private fun MarkdownView(l: Loaded.Text, find: FindState) {
    val c = PoemTheme.colors
    val (soft, strong) = findColors(c)
    MarkdownDocument(l.text) { blocks ->
        val finds = remember(blocks, find.query) { findInBlocks(blocks, find.query) }
        LaunchedEffect(finds) { find.report(finds.hits.size, finds.more) }
        val current = finds.hits.getOrNull(find.index)
        val list = rememberLazyListState()
        LaunchedEffect(current, find.active) {
            val hit = current ?: return@LaunchedEffect
            list.scrollToItem(hit.block + if (l.truncated) 1 else 0)
        }
        val highlight = remember(find.query, current, soft, strong) {
            if (find.query.isEmpty()) null
            else FindHighlight(find.query, soft, strong, current?.text, current?.occurrence ?: 0)
        }
        CompositionLocalProvider(LocalFindHighlight provides highlight) {
            LazyColumn(
                Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.navigationBars).testTag("viewer.markdown"),
                state = list,
                contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (l.truncated) item { TruncatedNote(Modifier.padding(bottom = 4.dp)) }
                itemsIndexed(blocks) { _, block -> MarkdownBlock(block, PoemType.Body) }
            }
        }
    }
}

/**
 * 等宽、可选中;按行分段放进懒加载列表,长文件也只排看得见的部分。长行自动折行。
 * 查找命中处标色;跳到某一处时先滚到它所在的段,再按文字排版的结果挪到那一行。
 */
@Composable
private fun PlainTextView(l: Loaded.Text, find: FindState) {
    val c = PoemTheme.colors
    val chunks = remember(l.text) { l.text.lines().chunked(LINES_PER_CHUNK).map { it.joinToString("\n") } }
    val finds = remember(chunks, find.query) { findInChunks(chunks, find.query) }
    LaunchedEffect(finds) { find.report(finds.hits.size, finds.more) }
    val current = finds.hits.getOrNull(find.index)
    val list = rememberLazyListState()
    val layouts = remember { mutableStateMapOf<Int, TextLayoutResult>() }
    // 排版结果只在查找时用来对准命中的那一行,查完就放掉,别让整份文件的排版一直留在内存里
    LaunchedEffect(find.active) { if (!find.active) layouts.clear() }
    val density = LocalDensity.current
    val (soft, strong) = findColors(c)
    LaunchedEffect(current, find.active) {
        val hit = current ?: return@LaunchedEffect
        val item = hit.chunk + if (l.truncated) 1 else 0
        list.scrollToItem(item)
        // 段可能比屏幕高(也可能在文件末尾,滚不到顶):等这一段排好版,再按它在视口里的位置挪到命中的那一行
        val layout = withTimeoutOrNull(1_000) { snapshotFlow { layouts[hit.chunk] }.filterNotNull().first() } ?: return@LaunchedEffect
        val box = runCatching { layout.getBoundingBox(hit.range.first) }.getOrNull() ?: return@LaunchedEffect
        val itemTop = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == item }?.offset ?: 0
        list.scrollBy(itemTop + box.top - with(density) { FindTopMargin.toPx() })
    }
    SelectionContainer {
        LazyColumn(
            Modifier.fillMaxSize().testTag("viewer.text"),
            state = list,
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 24.dp),
        ) {
            if (l.truncated) item { TruncatedNote(Modifier.padding(bottom = 12.dp)) }
            itemsIndexed(chunks) { index, chunk ->
                val focused = current?.takeIf { it.chunk == index }?.range
                val ranges = finds.byChunk[index].orEmpty()
                val shown = remember(chunk, ranges, focused, soft, strong) { chunk.withFind(ranges, focused, soft, strong) }
                Text(shown, style = MonoText, color = c.ink, onTextLayout = { if (find.active) layouts[index] = it })
            }
            item { Box(Modifier.windowInsetsPadding(WindowInsets.navigationBars)) }
        }
    }
}

/** 给 [ranges] 标上底色;[focused] 那一处用深色,好看出当前停在哪儿。 */
private fun String.withFind(ranges: List<IntRange>, focused: IntRange?, soft: Color, strong: Color): AnnotatedString =
    if (ranges.isEmpty()) AnnotatedString(this) else buildAnnotatedString {
        append(this@withFind)
        ranges.forEach { addStyle(SpanStyle(background = if (it == focused) strong else soft), it.first, it.last + 1) }
    }

/** 网页:一个新的 WebView,脚本打开、可双指缩放、按宽视口排版;点链接交给系统处理。 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun HtmlView(html: String) {
    AndroidView(
        factory = { ctx ->
            WebView(ctx).apply {
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                settings.useWideViewPort = true
                settings.loadWithOverviewMode = true
                settings.builtInZoomControls = true
                settings.displayZoomControls = false
                setBackgroundColor(android.graphics.Color.WHITE)
                loadDataWithBaseURL(null, html, "text/html", "utf-8", null)
            }
        },
        modifier = Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.navigationBars).testTag("viewer.html"),
        onRelease = { it.destroy() },
    )
}

/** 图片:铺满可见区域(按比例),双指缩放,放大后单指拖动,双击放大或还原。 */
@Composable
private fun PictureView(bitmap: Bitmap) {
    val zoom = remember { Zoom() }
    val image = remember(bitmap) { bitmap.asImageBitmap() }
    Image(
        image, null,
        Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.navigationBars).testTag("viewer.image")
            .pointerInput(zoom) { detectTapGestures(onDoubleTap = { zoom.toggle() }) }
            .zoomable(zoom, panWithOneFinger = true),
        contentScale = ContentScale.Fit,
    )
}

// ---------- PDF ----------

/** 打开的 PDF:各页的原始尺寸先读好(排版占位用),画页时一页一页来(渲染器同时只能开一页)。 */
private class PdfDoc(private val fd: ParcelFileDescriptor) {
    private val renderer = PdfRenderer(fd)
    private val lock = Mutex()
    val sizes: List<IntSize> = (0 until renderer.pageCount).map { i -> renderer.openPage(i).use { IntSize(it.width, it.height) } }

    suspend fun render(index: Int, widthPx: Int): Bitmap = lock.withLock {
        withContext(Dispatchers.IO) {
            renderer.openPage(index).use { page ->
                val height = (widthPx.toFloat() * page.height / page.width).roundToInt().coerceAtLeast(1)
                Bitmap.createBitmap(widthPx, height, Bitmap.Config.ARGB_8888).also {
                    it.eraseColor(android.graphics.Color.WHITE)
                    page.render(it, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                }
            }
        }
    }

    /** 等手上这一页画完再关。 */
    fun close() {
        CoroutineScope(Dispatchers.IO).launch {
            lock.withLock {
                runCatching { renderer.close() }
                runCatching { fd.close() }
            }
        }
    }
}

/** PDF:页按屏宽一列排开,只画看得见的页(滑走的页回收位图);双指缩放整列;底部「3 / 12」。 */
@Composable
private fun PdfView(uri: Uri, openElsewhere: () -> Unit) {
    val context = LocalContext.current
    val doc by produceState<Result<PdfDoc>?>(null, uri) {
        val opened = withContext(Dispatchers.IO) {
            runCatching { PdfDoc(context.contentResolver.openFileDescriptor(uri, "r") ?: error("打不开 $uri")) }
        }
        value = opened
        try { awaitCancellation() } finally { opened.getOrNull()?.close() }
    }
    val d = doc
    when {
        d == null -> Loading()
        d.isFailure -> Failure(stringResource(R.string.viewer_read_error), openElsewhere)
        else -> PdfPages(d.getOrThrow())
    }
}

@Composable
private fun PdfPages(doc: PdfDoc) {
    val c = PoemTheme.colors
    val list = rememberLazyListState()
    val zoom = remember { Zoom() }
    val current by remember(list) { derivedStateOf { currentPage(list) } }
    Box(Modifier.fillMaxSize()) {
        LazyColumn(
            Modifier.fillMaxSize().testTag("viewer.pdf").zoomable(zoom, panWithOneFinger = false),
            state = list,
            contentPadding = PaddingValues(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 64.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            itemsIndexed(doc.sizes) { index, size -> PdfPage(doc, index, size) }
        }
        if (doc.sizes.isNotEmpty()) {
            Text(
                "${current + 1} / ${doc.sizes.size}",
                Modifier.align(Alignment.BottomCenter).windowInsetsPadding(WindowInsets.navigationBars).padding(bottom = 12.dp)
                    .background(c.ink.copy(alpha = 0.72f), PoemShapes.Pill).padding(horizontal = 12.dp, vertical = 4.dp),
                style = PoemType.Label, color = c.bg,
            )
        }
    }
}

/** 视口中线所在的那一页。 */
private fun currentPage(list: LazyListState): Int {
    val info = list.layoutInfo
    val middle = (info.viewportStartOffset + info.viewportEndOffset) / 2
    return info.visibleItemsInfo.lastOrNull { it.offset <= middle }?.index ?: list.firstVisibleItemIndex
}

@Composable
private fun PdfPage(doc: PdfDoc, index: Int, size: IntSize) {
    val c = PoemTheme.colors
    BoxWithConstraints(
        Modifier.fillMaxWidth().aspectRatio(size.width.toFloat() / size.height.coerceAtLeast(1))
            .background(Color.White).border(0.5.dp, c.edge),
    ) {
        val widthPx = constraints.maxWidth
        val bitmap by produceState<Bitmap?>(null, doc, index, widthPx) {
            if (widthPx <= 0) return@produceState
            val b = runCatching { doc.render(index, widthPx) }.getOrNull() ?: return@produceState
            value = b
            // 滑出列表或尺寸变了:先撤下再回收,别让界面画到已回收的位图
            try { awaitCancellation() } finally { value = null; b.recycle() }
        }
        bitmap?.let { b ->
            val image = remember(b) { b.asImageBitmap() }
            Image(image, stringResource(R.string.viewer_page, index + 1), Modifier.fillMaxSize())
        }
    }
}

// ---------- 缩放 ----------

/** 缩放和平移的状态:1 到 5 倍,平移不超出放大后的边。 */
private class Zoom {
    var scale by mutableFloatStateOf(1f)
    var offset by mutableStateOf(Offset.Zero)

    fun apply(factor: Float, pan: Offset, size: IntSize) {
        scale = (scale * factor).coerceIn(1f, 5f)
        val maxX = (scale - 1f) * size.width / 2f
        val maxY = (scale - 1f) * size.height / 2f
        offset = Offset((offset.x + pan.x).coerceIn(-maxX, maxX), (offset.y + pan.y).coerceIn(-maxY, maxY))
    }

    fun toggle() {
        scale = if (scale > 1f) 1f else 2.5f
        offset = Offset.Zero
    }
}

/**
 * 双指缩放、平移;[panWithOneFinger] 为真时放大后单指也能拖。
 * 在事件的第一轮里先拿到,两指时滚动列表就收不到,单指照常滚。
 */
private fun Modifier.zoomable(zoom: Zoom, panWithOneFinger: Boolean): Modifier = this
    .pointerInput(zoom) {
        awaitEachGesture {
            awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            do {
                val event = awaitPointerEvent(PointerEventPass.Initial)
                val fingers = event.changes.count { it.pressed }
                if (fingers >= 2 || (panWithOneFinger && zoom.scale > 1f)) {
                    zoom.apply(event.calculateZoom(), event.calculatePan(), size)
                    event.changes.forEach { if (it.positionChanged()) it.consume() }
                }
            } while (event.changes.any { it.pressed })
        }
    }
    .graphicsLayer {
        scaleX = zoom.scale
        scaleY = zoom.scale
        translationX = zoom.offset.x
        translationY = zoom.offset.y
    }

// ---------- 状态 ----------

@Composable
private fun Loading() {
    Box(Modifier.fillMaxSize().testTag("viewer.loading"), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(Modifier.size(28.dp), color = PoemTheme.colors.accent, strokeWidth = 2.5.dp)
    }
}

@Composable
private fun Failure(message: String, openElsewhere: () -> Unit, modifier: Modifier = Modifier) {
    Column(
        modifier.fillMaxSize().padding(horizontal = 32.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(message, style = PoemType.Body, color = PoemTheme.colors.ink2, textAlign = TextAlign.Center)
        PoemButton(stringResource(R.string.viewer_open_elsewhere), openElsewhere, kind = ButtonKind.Secondary, size = ButtonSize.Medium)
    }
}

@Composable
private fun TruncatedNote(modifier: Modifier = Modifier) {
    Text(stringResource(R.string.viewer_truncated), modifier, style = PoemType.Caption, color = PoemTheme.colors.ink3)
}
