package jensen.poem.ui

import jensen.poem.ui.theme.PoemTheme

import android.widget.Toast
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.happy.link.CaptchaAnswer
import jensen.poem.happy.link.RelayException
import jensen.poem.happy.link.RelayFailure
import jensen.poem.happy.link.failure
import jensen.poem.happy.link.validAccountEmail
import jensen.poem.happy.link.validNewAccountPassword
import androidx.compose.foundation.layout.imePadding
import androidx.compose.ui.text.input.ImeAction
import jensen.poem.ui.components.FieldBox
import jensen.poem.ui.components.InputRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.PoemCard
import jensen.poem.ui.components.SubPage
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * 连接电脑 = 账号登录。电脑和手机用同一个账号登录同一台服务器,手机就能看到电脑上的会话,
 * 不需要扫码或配对。没有账号就在这里注册(注册成功即已登录,提示后直接进对话页)。
 * 登录/注册的协议在 [ComputerHub.loginRelay](纯 JVM,有测试);这里只画界面:
 * 图片验证码(点击刷新,任何失败后自动换一张)、需要两步验证时多一个验证码输入框。
 */
@Composable
fun ComputerPairScreen(hub: ComputerHub, onBack: () -> Unit, onDone: () -> Unit) {
    androidx.activity.compose.BackHandler(onBack = onBack)
    var server by rememberSaveable { mutableStateOf(hub.lastServer.orEmpty()) }
    var username by rememberSaveable { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var confirmPassword by remember { mutableStateOf("") }
    var register by rememberSaveable { mutableStateOf(false) }
    var forgot by remember { mutableStateOf(false) }
    var email by remember { mutableStateOf("") }
    var emailProof by remember { mutableStateOf<jensen.poem.happy.link.EmailProof?>(null) }
    if (forgot) {
        EmailResetScreen(hub, server) { forgot = false }
        return
    }
    var busy by remember { mutableStateOf(false) }
    var error by rememberSaveable { mutableStateOf<String?>(null) }
    var bannedMessage by rememberSaveable { mutableStateOf<String?>(null) }
    bannedMessage?.let { msg ->
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { bannedMessage = null },
            title = { androidx.compose.material3.Text(stringResource(R.string.account_ban_title)) },
            text = { androidx.compose.material3.Text(msg) },
            confirmButton = {
                androidx.compose.material3.TextButton(onClick = { bannedMessage = null }) {
                    androidx.compose.material3.Text(stringResource(R.string.account_ban_ok))
                }
            },
        )
    }
    var captchaCode by rememberSaveable { mutableStateOf("") }
    var captchaId by rememberSaveable { mutableStateOf<String?>(null) }
    var captchaSvg by rememberSaveable { mutableStateOf<String?>(null) }
    var captchaFailed by rememberSaveable { mutableStateOf(false) }
    var registrationOpen by rememberSaveable { mutableStateOf(true) }
    var challenge by remember { mutableStateOf<String?>(null) }
    var totp by remember { mutableStateOf("") }
    var captchaJob by remember { mutableStateOf<Job?>(null) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current

    /** 换一张新验证码(一次性,任何失败后都要换);取不到就显示"点击重试"。 */
    fun refreshCaptcha() {
        captchaJob?.cancel()
        captchaCode = ""
        captchaSvg = null
        captchaId = null
        captchaFailed = false
        if (server.isBlank()) return
        val requestServer = server
        captchaJob = scope.launch {
            try {
                val c = hub.fetchCaptcha(requestServer)
                if (server != requestServer) return@launch
                captchaId = c.id
                captchaSvg = c.svg
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                captchaFailed = true
                if (error == null) error = (e as? RelayException)?.let { AccountErrors.message(it) } ?: UserFacingError.message(e)
            }
        }
    }

    LaunchedEffect(server) {
        captchaJob?.cancel()
        captchaSvg = null
        captchaId = null
        captchaCode = ""
        captchaFailed = false
        challenge = null
        totp = ""
        error = null
        registrationOpen = false
        if (server.isBlank()) return@LaunchedEffect
        delay(350)
        refreshCaptcha()
        try {
            registrationOpen = hub.registrationEnabled(server)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
        }
        if (!registrationOpen) register = false
    }

    fun submit() {
        if (busy) return
        if (register && challenge == null && (emailProof == null || !validAccountEmail(email) ||
                !validNewAccountPassword(password) || password != confirmPassword)) return
        // If refreshing the one-time captcha failed after a connection error, let the primary
        // action retry it instead of leaving the registration form looking permanently disabled.
        if (challenge == null && captchaId == null) { refreshCaptcha(); return }
        if (challenge == null && captchaCode.isBlank()) return
        busy = true
        error = null
        val pending = challenge
        scope.launch {
            try {
                if (pending != null) {
                    hub.loginTwoFactor(server, password, pending, totp)
                } else {
                    hub.loginRelay(server, username.trim(), password, register, captchaId?.let { CaptchaAnswer(it, captchaCode) }, email, emailProof)
                }
                // 注册成功时服务器已经给了令牌:直接是登录状态,提示一下就进对话页
                if (register && pending == null) {
                    Toast.makeText(context, context.getString(R.string.account_register_success), Toast.LENGTH_LONG).show()
                }
                onDone()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                val relay = e as? RelayException
                when {
                    relay?.code == "2fa_required" && relay.challenge != null -> {
                        challenge = relay.challenge
                        totp = ""
                    }
                    relay?.failure == RelayFailure.AccountBanned -> {
                        bannedMessage = AccountErrors.banMessage(relay)
                        refreshCaptcha()
                    }
                    relay?.failure == RelayFailure.TotpInvalid -> {
                        error = AccountErrors.message(relay)
                        totp = ""
                    }
                    else -> {
                        error = relay?.let { AccountErrors.message(it) } ?: UserFacingError.message(e)
                        if (relay?.failure == RelayFailure.ChallengeExpired) { challenge = null; totp = "" }
                        if (relay?.failure == RelayFailure.RegistrationDisabled) registrationOpen = false
                        refreshCaptcha()
                    }
                }
            } finally {
                busy = false
            }
        }
    }

    // 输入法弹出时给内容让出空间:SubPage 的滚动区只留了导航栏边距,键盘会盖住焦点所在的输入框。
    SubPage(
        stringResource(if (register) R.string.account_register_title else R.string.account_login_title), onBack,
        modifier = Modifier.imePadding(),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            // 说明收成一小段文字(原来是一张带 64dp 图标的大卡片,占掉近半个屏幕)
            Text(stringResource(R.string.poem_account_title), style = PoemType.Title, color = PoemTheme.colors.ink)
            Text(stringResource(R.string.poem_account_subtitle), style = PoemType.Caption, color = PoemTheme.colors.ink2)
            var serverOptions by remember { mutableStateOf(false) }
            androidx.compose.material3.TextButton({ serverOptions = !serverOptions }, enabled = !busy) {
                Text(stringResource(R.string.login_connection_options))
            }
            if (serverOptions) FieldBox(stringResource(R.string.account_server), server,
                { if (!busy) server = it }, stringResource(R.string.account_server_hint), secret = true, keyboard = KeyboardType.Uri)
            FieldBox(stringResource(R.string.account_username), username, { if (!busy && challenge == null) username = it }, stringResource(R.string.account_username))
            FieldBox(
                stringResource(R.string.account_password), password, { if (!busy && challenge == null) password = it }, stringResource(R.string.account_password),
                secret = true, keyboard = KeyboardType.Password, imeAction = if (challenge != null) ImeAction.Next else ImeAction.Next,
            )
            if (register && challenge == null) {
                FieldBox(stringResource(R.string.acct_new_password2), confirmPassword,
                    { if (!busy) confirmPassword = it }, "", secret = true, keyboard = KeyboardType.Password)
                Text(stringResource(R.string.email_auth_password_rules), style = PoemType.Caption, color = PoemTheme.colors.ink2)
                if (confirmPassword.isNotEmpty() && password != confirmPassword) {
                    Text(stringResource(R.string.acct_password_mismatch), style = PoemType.Caption, color = PoemTheme.colors.bad)
                }
            }
            if (challenge != null) {
                Text(stringResource(R.string.account_totp_needed), style = PoemType.Caption, color = PoemTheme.colors.ink2)
                FieldBox(
                    stringResource(R.string.account_totp_hint), totp, { totp = it.filter(Char::isDigit).take(6) },
                    stringResource(R.string.account_totp_hint), keyboard = KeyboardType.NumberPassword, imeAction = ImeAction.Done,
                    onDone = { if (!busy && totp.length == 6) submit() },
                )
            } else {
                if (register) {
                    FieldBox(stringResource(R.string.acct_email), email, { if (!busy) { email = it.take(128); error = null } }, "", keyboard = KeyboardType.Email)
                    EmailCodeField("$server:register:$email", !busy && validAccountEmail(email),
                        { hub.requestEmailCode(server, email, "register") }, { emailProof = it },
                        { error = (it as? RelayException)?.let { e -> AccountErrors.message(e) } ?: UserFacingError.message(it) },
                        onRequest = { error = null })
                    Text(stringResource(R.string.email_auth_hint), style = PoemType.Hint, color = PoemTheme.colors.ink3)
                }
                FieldBox(
                    stringResource(R.string.account_captcha_hint), captchaCode, { captchaCode = it.take(8) }, stringResource(R.string.account_captcha_hint),
                    imeAction = ImeAction.Done,
                    onDone = { if (!busy && captchaId != null && captchaCode.isNotBlank() && server.isNotBlank() && username.isNotBlank() && password.isNotEmpty()) submit() },
                    trailing = {
                        CaptchaImage(
                            captchaSvg, loading = captchaSvg == null && !captchaFailed, failed = captchaFailed,
                            onRefresh = { if (!busy) refreshCaptcha() },
                        )
                    },
                )
                Text(stringResource(R.string.account_captcha_tap), style = PoemType.Hint, color = PoemTheme.colors.ink3)
            }
            PoemButton(
                stringResource(
                    if (challenge != null) R.string.account_totp_button
                    else if (register) R.string.account_register_button else R.string.account_login_button,
                ),
                { submit() }, Modifier.fillMaxWidth(),
                enabled = server.isNotBlank() && username.isNotBlank() && password.isNotEmpty() && !busy &&
                    (if (challenge != null) totp.length == 6 else (captchaId != null && captchaCode.isNotBlank() || captchaFailed) &&
                        (!register || (emailProof != null && validAccountEmail(email) && validNewAccountPassword(password) && password == confirmPassword))),
            )
            error?.let { Text(it, style = PoemType.Caption, color = PoemTheme.colors.bad) }
            if (busy) Text(stringResource(R.string.account_working), Modifier.padding(top = 8.dp), style = PoemType.Body, color = PoemTheme.colors.ink2)
            if (!register && challenge == null) TextButton({ password = ""; confirmPassword = ""; emailProof = null; error = null; forgot = true }, enabled = !busy) { Text(stringResource(R.string.email_auth_forgot)) }
            if (challenge != null) {
                Text(
                    stringResource(R.string.acct_cancel),
                    Modifier.fillMaxWidth().clickable(enabled = !busy) { challenge = null; totp = ""; error = null; refreshCaptcha() }.padding(vertical = 6.dp),
                    style = PoemType.Caption, color = PoemTheme.colors.ink2, textAlign = TextAlign.Center,
                )
            } else if (register || registrationOpen) {
                Text(
                    stringResource(if (register) R.string.account_switch_to_login else R.string.account_switch_to_register),
                    Modifier.fillMaxWidth().clickable(enabled = !busy) {
                        register = !register; password = ""; confirmPassword = ""; emailProof = null; error = null; refreshCaptcha()
                    }.padding(vertical = 6.dp),
                    style = PoemType.Caption, color = PoemTheme.colors.ink2, textAlign = TextAlign.Center,
                )
            }
        }
    }
}
