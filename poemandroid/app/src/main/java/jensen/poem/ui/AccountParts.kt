package jensen.poem.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color as AColor
import android.net.Uri
import android.util.Base64
import android.webkit.WebView
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import jensen.poem.R
import jensen.poem.happy.link.RelayException
import jensen.poem.happy.link.RelayFailure
import jensen.poem.happy.link.failure
import jensen.poem.i18n.tr
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import java.io.ByteArrayOutputStream

/**
 * 服务器验证码图片(SVG 源码)。工程里没有 SVG 库,用关掉脚本和联网的 WebView 渲染;
 * 点击(盖在上面的透明层接住,WebView 本身不接触摸)刷新。
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun CaptchaImage(svg: String?, loading: Boolean, failed: Boolean, onRefresh: () -> Unit, modifier: Modifier = Modifier) {
    val c = PoemTheme.colors
    Box(
        modifier.width(168.dp).height(60.dp).clip(RoundedCornerShape(10.dp)).background(Color.White)
            .clickable(onClick = onRefresh),
        contentAlignment = Alignment.Center,
    ) {
        if (svg != null) {
            AndroidView(
                factory = { ctx ->
                    WebView(ctx).apply {
                        settings.javaScriptEnabled = false
                        settings.blockNetworkLoads = true
                        settings.allowFileAccess = false
                        settings.allowContentAccess = false
                        isVerticalScrollBarEnabled = false
                        isHorizontalScrollBarEnabled = false
                        isFocusable = false
                        isClickable = false
                        setBackgroundColor(AColor.WHITE)
                    }
                },
                update = { web ->
                    if (web.tag != svg) {
                        web.tag = svg
                        // 用固定像素尺寸:svg 的 width/height 换成容器大小(168x60),viewBox 负责缩放。
                        // 之前写 height:100%,在 WebView 里解析成 0,验证码是一片空白。
                        val sized = svg
                            .replaceFirst(Regex("""width="\d+"\s+height="\d+""""), """width="168" height="60"""")
                            .replaceFirst(Regex("""viewBox="([\d.]+)[ ,]+([\d.]+)[ ,]+([\d.]+)[ ,]+([\d.]+)""""), """viewBox="${'$'}1 ${'$'}2 ${'$'}3 ${'$'}4" preserveAspectRatio="none"""")
                        val html = "<html><head><meta name=\"viewport\" content=\"width=168,initial-scale=1\">" +
                            "<style>html,body{margin:0;padding:0;background:#fff;overflow:hidden}svg{display:block}</style>" +
                            "</head><body>" + sized + "</body></html>"
                        web.loadDataWithBaseURL(null, html, "text/html", "utf-8", null)
                    }
                },
                onRelease = { it.destroy() },
                modifier = Modifier.width(168.dp).height(60.dp),
            )
            // 盖一层透明的,接住点击
            Box(Modifier.width(168.dp).height(60.dp).clickable(onClick = onRefresh))
        } else {
            Text(
                stringResource(if (failed) R.string.account_captcha_failed else R.string.account_captcha_loading),
                style = PoemType.Hint, color = if (failed) c.bad else Color.Gray, textAlign = TextAlign.Center,
            )
        }
    }
}

/** 把服务器错误变成本地化的一句话;按机器可读的 code 选文案,不认识的带上服务器原话。 */
object AccountErrors {
    /** 封禁提示:带解封时间(永久则说永久)和原因。 */
    fun banMessage(e: RelayException): String {
        val until = e.bannedUntil?.let { java.text.DateFormat.getDateTimeInstance().format(java.util.Date(it)) }
        val head = if (until == null) tr(R.string.account_ban_forever) else tr(R.string.account_ban_until, until)
        return if (e.banReason.isNullOrBlank()) head else head + "\n" + tr(R.string.account_ban_reason, e.banReason.orEmpty())
    }

    fun message(e: RelayException): String = UserFacingError.redact(when (e.code) {
        "email_invalid" -> tr(R.string.email_auth_invalid_email)
        "email_code_invalid" -> tr(R.string.email_auth_invalid_code)
        "email_taken" -> tr(R.string.email_auth_email_taken)
        "email_binding_required", "email_verification_required" -> tr(R.string.email_auth_unverified)
        "email_unavailable" -> tr(R.string.email_auth_unavailable)
        "email_send_failed" -> e.message?.takeIf { it.isNotBlank() } ?: tr(R.string.email_auth_send_failed)
        "email_rate_limited", "email_busy" -> tr(R.string.email_auth_rate_limited)
        "password_invalid" -> tr(R.string.email_auth_password_rules)
        else -> when (e.failure) {
        RelayFailure.CaptchaInvalid -> tr(R.string.account_err_captcha)
        RelayFailure.UsernameTaken -> tr(R.string.account_err_taken)
        RelayFailure.RegistrationDisabled -> tr(R.string.account_err_closed)
        RelayFailure.InvalidInput -> tr(R.string.account_err_input, e.message.orEmpty())
        RelayFailure.InvalidCredentials -> tr(R.string.account_err_credentials)
        RelayFailure.AccountDisabled -> tr(R.string.account_err_disabled)
        RelayFailure.AccountBanned -> banMessage(e)
        RelayFailure.TooManyAttempts -> tr(R.string.account_err_too_many)
        RelayFailure.TotpInvalid -> tr(R.string.account_err_totp)
        RelayFailure.ChallengeExpired -> tr(R.string.account_err_challenge)
        RelayFailure.TokenRejected -> tr(R.string.account_err_token)
        RelayFailure.Network -> tr(R.string.account_err_network)
        RelayFailure.TwoFactorRequired, RelayFailure.Other -> tr(R.string.account_err_other, e.message.orEmpty())
        }
    })
}

/** 头像:从相册选的图缩到 ≤256×256,JPEG 压到 ≤256KB,返回 `data:image/jpeg;base64,...`;读不了返回 null。 */
object AvatarImage {
    const val MAX_SIDE = 256
    const val MAX_BYTES = 256 * 1024

    fun encode(context: Context, uri: Uri): String? = try {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        context.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) null else {
            var sample = 1
            while (bounds.outWidth / (sample * 2) >= MAX_SIDE && bounds.outHeight / (sample * 2) >= MAX_SIDE) sample *= 2
            val decoded = context.contentResolver.openInputStream(uri)?.use {
                BitmapFactory.decodeStream(it, null, BitmapFactory.Options().apply { inSampleSize = sample })
            }
            decoded?.let { compress(it) }
        }
    } catch (_: Exception) {
        null
    } catch (_: OutOfMemoryError) {
        null
    }

    private fun compress(source: Bitmap): String? {
        val scale = minOf(1f, MAX_SIDE.toFloat() / maxOf(source.width, source.height))
        val w = maxOf(1, (source.width * scale).toInt())
        val h = maxOf(1, (source.height * scale).toInt())
        // 白底(JPEG 没有透明)
        val flat = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        Canvas(flat).apply {
            drawColor(AColor.WHITE)
            drawBitmap(Bitmap.createScaledBitmap(source, w, h, true), 0f, 0f, null)
        }
        var quality = 90
        while (true) {
            val out = ByteArrayOutputStream()
            flat.compress(Bitmap.CompressFormat.JPEG, quality, out)
            val bytes = out.toByteArray()
            if (bytes.size <= MAX_BYTES) return "data:image/jpeg;base64," + Base64.encodeToString(bytes, Base64.NO_WRAP)
            if (quality <= 30) return null
            quality -= 15
        }
    }

    /** 服务器给的 data URL 解成位图;不是图返回 null。 */
    fun decode(dataUrl: String?): Bitmap? {
        val comma = dataUrl?.indexOf(',') ?: return null
        if (comma < 0 || !dataUrl.startsWith("data:image/")) return null
        return try {
            val bytes = Base64.decode(dataUrl.substring(comma + 1), Base64.DEFAULT)
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
        } catch (_: Exception) {
            null
        }
    }
}
