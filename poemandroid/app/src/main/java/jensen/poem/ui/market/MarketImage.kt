package jensen.poem.ui.market

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.ui.Alignment
import androidx.compose.ui.unit.dp
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.Dp
import jensen.poem.R
import jensen.poem.core.net.NetProxy
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.Request
import java.util.Collections

/** 只加载 https 的图片;其他协议、空地址、加载失败都返回 null,界面显示占位。 */
internal object MarketImages {
    /** 进程内缓存,防止列表滚动反复下载。上限 64 张。 */
    private val cache: MutableMap<String, Bitmap> = Collections.synchronizedMap(
        object : LinkedHashMap<String, Bitmap>(64, 0.75f, true) {
            override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Bitmap>?): Boolean = size > 64
        },
    )

    /**
     * 与市场地址同一套规则：https，或本机回环（localhost / 127.0.0.1 / 10.0.2.2）的 http（开发联调）。
     * 其他 http、相对路径、file:、data: 一律拒绝。
     */
    fun isAllowed(url: String?): Boolean {
        if (url == null) return false
        val u = url.trim()
        if (u.startsWith("https://", ignoreCase = true)) return true
        if (!u.startsWith("http://", ignoreCase = true)) return false
        val host = runCatching { java.net.URI(u).host?.lowercase() }.getOrNull() ?: return false
        return host in jensen.poem.plugin.market.MarketConfig.LOCAL_HOSTS
    }

    suspend fun load(url: String): Bitmap? {
        if (!isAllowed(url)) return null
        cache[url]?.let { return it }
        return withContext(Dispatchers.IO) {
            runCatching {
                val request = Request.Builder().url(url).get().build()
                NetProxy.shared.client().newCall(request).execute().use { resp ->
                    if (!resp.isSuccessful) return@use null
                    val bytes = resp.body?.bytes() ?: return@use null
                    if (bytes.size > MAX_BYTES) return@use null
                    BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
                }
            }.getOrNull()?.also { cache[url] = it }
        }
    }

    private const val MAX_BYTES = 2 * 1024 * 1024
}

/** 插件图标:https 图片或占位。 */
@Composable
internal fun MarketIcon(url: String?, size: Dp) {
    val bitmap by produceState<Bitmap?>(initialValue = null, url) { value = url?.let { MarketImages.load(it) } }
    val b = bitmap
    if (b != null) {
        Image(b.asImageBitmap(), stringResource(R.string.market_no_image), Modifier.size(size), contentScale = ContentScale.Crop)
    } else {
        Icon(PoemIcons.Spark, stringResource(R.string.market_no_image), Modifier.size(size), tint = PoemTheme.colors.ink3)
    }
}

/** 截图画廊里的一张:沿用 [MarketImages] 的 https 限制、体积上限与缓存;加载失败显示占位。 */
@Composable
internal fun MarketScreenshot(url: String) {
    val bitmap by produceState<Bitmap?>(initialValue = null, url) { value = MarketImages.load(url) }
    val b = bitmap
    val shape = Modifier.height(180.dp).widthIn(min = 100.dp, max = 320.dp)
    if (b != null) {
        Image(b.asImageBitmap(), stringResource(R.string.market_screenshots), shape, contentScale = ContentScale.Fit)
    } else {
        Box(shape.width(100.dp), contentAlignment = Alignment.Center) {
            Icon(PoemIcons.Spark, stringResource(R.string.market_no_image), Modifier.size(32.dp), tint = PoemTheme.colors.ink3)
        }
    }
}
