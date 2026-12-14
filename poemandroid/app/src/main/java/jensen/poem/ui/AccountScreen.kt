package jensen.poem.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.text.format.DateUtils
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.happy.link.AccountDevice
import jensen.poem.happy.link.AccountProfile
import jensen.poem.happy.link.RelayException
import jensen.poem.happy.link.TwoFactorSetup
import jensen.poem.happy.link.isTokenRejected
import jensen.poem.happy.link.validAccountEmail
import jensen.poem.happy.link.validNewAccountPassword
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.FooterNote
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.InputRow
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.RowActions
import jensen.poem.ui.components.RowChevron
import jensen.poem.ui.components.RowValue
import jensen.poem.ui.components.SubPage
import jensen.poem.ui.components.ValueTone
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

private enum class AccountPage { Home, Profile, Security, Email, Password, TwoFactor, Devices }

/**
 * 账号首页为卡片入口，安全设置和资料各自在独立页面中编辑。
 * 协议在 [jensen.poem.happy.link.AccountApi](纯 JVM,有测试);令牌失效(401)时 [ComputerHub] 已清掉本地账号,
 * 这里调 [onSignedOut] 回登录界面。
 */
@Composable
fun AccountScreen(hub: ComputerHub, onBack: () -> Unit, onSignedOut: () -> Unit, onNeedLogin: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var profile by remember { mutableStateOf<AccountProfile?>(null) }
    var devices by remember { mutableStateOf<List<AccountDevice>>(emptyList()) }
    var page by rememberSaveable { mutableStateOf(AccountPage.Home) }
    var devicesLoading by remember { mutableStateOf(false) }
    var devicesFailed by remember { mutableStateOf(false) }
    var deviceRefresh by remember { mutableStateOf(0) }
    var loadError by remember { mutableStateOf<String?>(null) }
    var message by remember { mutableStateOf<String?>(null) }
    var isError by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var nickname by remember { mutableStateOf("") }
    var phone by remember { mutableStateOf("") }
    var email by remember { mutableStateOf("") }
    var oldPassword by remember { mutableStateOf("") }
    var newPassword by remember { mutableStateOf("") }
    var newPassword2 by remember { mutableStateOf("") }
    var setup by remember { mutableStateOf<TwoFactorSetup?>(null) }
    var disablingTotp by remember { mutableStateOf(false) }
    var totpCode by remember { mutableStateOf("") }
    var confirmLogout by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<AccountDevice?>(null) }
    var emailProof by remember { mutableStateOf<jensen.poem.happy.link.EmailProof?>(null) }
    var oldEmailProof by remember { mutableStateOf<jensen.poem.happy.link.EmailProof?>(null) }
    var passwordProof by remember { mutableStateOf<jensen.poem.happy.link.EmailProof?>(null) }
    var twoFactorProof by remember { mutableStateOf<jensen.poem.happy.link.EmailProof?>(null) }
    var emailEpoch by remember { mutableStateOf(0) }
    var showRecoveryCode by remember { mutableStateOf(false) }

    fun navigate(target: AccountPage) {
        if (busy) return
        message = null
        // A code field is disposed when leaving its page; never keep its proof alive.
        emailProof = null; oldEmailProof = null; passwordProof = null; twoFactorProof = null
        oldPassword = ""; newPassword = ""; newPassword2 = ""
        setup = null; disablingTotp = false; totpCode = ""
        page = target
    }

    val back: () -> Unit = {
        if (!busy) when (page) {
            AccountPage.Home -> onBack()
            AccountPage.Email, AccountPage.Password, AccountPage.TwoFactor -> navigate(AccountPage.Security)
            else -> navigate(AccountPage.Home)
        }
    }
    androidx.activity.compose.BackHandler(onBack = back)

    fun fill(p: AccountProfile) {
        profile = p
        nickname = p.nickname.orEmpty()
        phone = p.phone.orEmpty()
        email = p.email.orEmpty()
    }

    fun report(e: Exception) {
        if (e is CancellationException) throw e
        val relay = e as? RelayException
        if (relay != null && relay.isTokenRejected) {
            // ComputerHub.accountCall 已经清了本地账号
            Toast.makeText(context, AccountErrors.message(relay), Toast.LENGTH_LONG).show()
            onSignedOut()
            return
        }
        message = relay?.let { AccountErrors.message(it) } ?: UserFacingError.message(e)
        isError = true
    }

    fun ok(text: String) { message = text; isError = false }

    fun clearMessage() { message = null; isError = false }

    /** 跑一个动作:忙时不重复,异常变成提示。 */
    fun act(block: suspend () -> Unit) {
        if (busy) return
        busy = true
        message = null
        scope.launch {
            try { block() } catch (e: Exception) { report(e) } finally { busy = false }
        }
    }

    suspend fun reload() {
        fill(hub.accountCall { it.me() })
    }

    LaunchedEffect(page, deviceRefresh) {
        if (page != AccountPage.Devices) return@LaunchedEffect
        devicesLoading = true
        devicesFailed = false
        try {
            devices = hub.accountCall { it.devices() }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            devicesFailed = true
            report(e)
        } finally {
            devicesLoading = false
        }
    }

    LaunchedEffect(Unit) {
        if (hub.account == null) { onNeedLogin(); return@LaunchedEffect }
        try {
            reload()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            val relay = e as? RelayException
            if (relay != null && relay.isTokenRejected) onSignedOut()
            else loadError = relay?.let { AccountErrors.message(it) } ?: UserFacingError.message(e)
        }
    }

    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) act {
            val data = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { AvatarImage.encode(context, uri) }
            if (data == null) { message = context.getString(R.string.acct_avatar_failed); isError = true }
            else { fill(hub.accountCall { it.updateProfile(mapOf("avatar" to data)) }); ok(context.getString(R.string.acct_saved)) }
        }
    }

    val title = when (page) {
        AccountPage.Home -> R.string.acct_title
        AccountPage.Profile -> R.string.acct_user_info
        AccountPage.Security -> R.string.acct_security
        AccountPage.Email -> R.string.acct_email
        AccountPage.Password -> R.string.acct_password_section
        AccountPage.TwoFactor -> R.string.acct_2fa_section
        AccountPage.Devices -> R.string.acct_devices_section
    }
    androidx.compose.runtime.key(page) {
    SubPage(stringResource(title), back, modifier = Modifier.then(
        if (page in setOf(AccountPage.Profile, AccountPage.Email, AccountPage.Password, AccountPage.TwoFactor)) Modifier.imePadding() else Modifier,
    )) {
        val c = PoemTheme.colors
        val me = profile
        if (me == null) {
            Text(
                loadError ?: stringResource(R.string.acct_loading), Modifier.padding(24.dp),
                style = PoemType.Body, color = if (loadError != null) c.bad else c.ink2,
            )
            if (loadError != null) PoemButton(stringResource(R.string.acct_retry), {
                loadError = null
                scope.launch { try { reload() } catch (e: CancellationException) { throw e } catch (e: Exception) { loadError = (e as? RelayException)?.let { AccountErrors.message(it) } ?: UserFacingError.message(e) } }
            }, Modifier.fillMaxWidth())
            return@SubPage
        }
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            message?.let { Text(it, style = PoemType.Caption, color = if (isError) c.bad else c.ok) }
            if (page == AccountPage.Home) {
                AccountOverview(me, !busy,
                    onProfile = { navigate(AccountPage.Profile) },
                    onSecurity = { navigate(AccountPage.Security) },
                    onDevices = { navigate(AccountPage.Devices) },
                    onLogout = { confirmLogout = true },
                )
            }
            if (page == AccountPage.Security) {
                GroupCard {
                    ListRow(PoemIcons.Message, stringResource(R.string.acct_email),
                        stringResource(if (me.emailVerified) R.string.email_auth_verified else R.string.email_auth_unverified),
                        first = true, onClick = { navigate(AccountPage.Email) }) { RowChevron() }
                }
                GroupCard {
                    ListRow(PoemIcons.Key, stringResource(R.string.acct_password_section), stringResource(R.string.acct_password_hint),
                        first = true, onClick = { navigate(AccountPage.Password) }) { RowChevron() }
                }
                GroupCard {
                    ListRow(PoemIcons.Lock, stringResource(R.string.acct_2fa_section),
                        stringResource(if (me.totpEnabled) R.string.acct_2fa_on else R.string.acct_2fa_off),
                        first = true, onClick = { navigate(AccountPage.TwoFactor) }) { RowChevron() }
                }
                GroupCard {
                    ListRow(PoemIcons.Key, stringResource(R.string.acct_recovery_code), stringResource(R.string.acct_recovery_code_hint),
                        first = true, onClick = { showRecoveryCode = true }) { RowChevron() }
                }
            }
            if (page == AccountPage.Profile) {
            // 头像和名字
            GroupCard {
                Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                    val bitmap = remember(me.avatar) { AvatarImage.decode(me.avatar) }
                    Box(
                        Modifier.size(64.dp).clip(CircleShape).background(c.ink.copy(alpha = 0.06f))
                            .clickable(enabled = !busy) { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
                        contentAlignment = Alignment.Center,
                    ) {
                        if (bitmap != null) Image(bitmap.asImageBitmap(), null, Modifier.size(64.dp), contentScale = ContentScale.Crop)
                        else Text((me.nickname ?: me.username).take(1).uppercase(), style = PoemType.Title, color = c.ink)
                    }
                    Column(Modifier.weight(1f)) {
                        Text(me.nickname?.takeIf { it.isNotBlank() } ?: me.username, style = PoemType.Title, color = c.ink)
                        Text("@" + me.username, style = PoemType.Caption, color = c.ink3)
                        Text(
                            stringResource(R.string.acct_avatar_change),
                            Modifier.padding(top = 4.dp).clickable(enabled = !busy) { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
                            style = PoemType.Caption, color = c.accent,
                        )
                    }
                }
            }

            GroupLabel(stringResource(R.string.acct_profile))
            GroupCard {
                ListRow(null, stringResource(R.string.acct_username), first = true) { RowValue(me.username) }
                ListRow(null, stringResource(R.string.acct_created)) { RowValue(formatTime(context, me.createdAt)) }
                ListRow(null, stringResource(R.string.acct_last_login)) { RowValue(formatTime(context, me.lastLoginAt)) }
                InputRow(stringResource(R.string.acct_nickname), nickname, { nickname = it.take(32) }, stringResource(R.string.acct_not_set))
                InputRow(stringResource(R.string.acct_phone), phone, { phone = it.take(16) }, stringResource(R.string.acct_not_set), keyboard = KeyboardType.Phone)
                RowActions {
                    PoemButton(stringResource(R.string.acct_save), {
                        act {
                            // 只发改过的字段;清空用 null
                            val changes = HashMap<String, String?>()
                            if (nickname.trim() != me.nickname.orEmpty()) changes["nickname"] = nickname.trim().ifEmpty { null }
                            if (phone.trim() != me.phone.orEmpty()) changes["phone"] = phone.trim().ifEmpty { null }
                            if (changes.isNotEmpty()) fill(hub.accountCall { it.updateProfile(changes) })
                            ok(context.getString(R.string.acct_saved))
                        }
                    }, size = ButtonSize.Small, enabled = !busy)
                }
            }
            }

            if (page == AccountPage.Email) {
            GroupLabel(stringResource(R.string.acct_email))
            GroupCard {
                ListRow(null, stringResource(R.string.acct_email), first = true) {
                    RowValue(stringResource(if (me.emailVerified) R.string.email_auth_verified else R.string.email_auth_unverified))
                }
                InputRow(stringResource(R.string.acct_email), email, { if (!busy) { email = it.take(128); clearMessage() } }, stringResource(R.string.acct_not_set), keyboard = KeyboardType.Email)
                EmailCodeField("bind:$email:$emailEpoch", !busy && validAccountEmail(email),
                    { hub.accountCall { it.requestEmailCode("bind-email", email) } }, { emailProof = it }, ::report,
                    onRequest = ::clearMessage)
                if (me.emailVerified && email.trim().lowercase() != me.email.orEmpty()) {
                    EmailCodeField("old:$emailEpoch", !busy,
                        { hub.accountCall { it.requestEmailCode("change-email") } }, { oldEmailProof = it }, ::report,
                        label = stringResource(R.string.email_auth_old_code), onRequest = ::clearMessage)
                }
                RowActions {
                    PoemButton(stringResource(R.string.email_auth_bind), {
                        val proof = emailProof ?: return@PoemButton
                        act { fill(hub.bindEmail(email, proof, oldEmailProof)); emailEpoch++; ok(context.getString(R.string.acct_saved)) }
                    }, size = ButtonSize.Small, enabled = !busy && emailProof != null &&
                        (!me.emailVerified || email.trim().lowercase() == me.email.orEmpty() || oldEmailProof != null))
                }
            }
            }

            if (page == AccountPage.Password) {
            GroupLabel(stringResource(R.string.acct_password_section))
            if (!me.emailVerified) EmailBindingRequired { navigate(AccountPage.Email) }
            Text(stringResource(R.string.email_auth_password_rules), style = PoemType.Caption, color = c.ink2)
            GroupCard {
                InputRow(stringResource(R.string.acct_old_password), oldPassword, { oldPassword = it }, stringResource(R.string.acct_old_password), first = true, secret = true, labelWidth = 120.dp)
                InputRow(stringResource(R.string.acct_new_password), newPassword, { newPassword = it }, stringResource(R.string.acct_new_password), secret = true, labelWidth = 120.dp)
                InputRow(stringResource(R.string.acct_new_password2), newPassword2, { newPassword2 = it }, stringResource(R.string.acct_new_password2), secret = true, labelWidth = 120.dp)
                EmailCodeField("password:$emailEpoch", !busy && me.emailVerified,
                    { hub.accountCall { it.requestEmailCode("change-password") } }, { passwordProof = it }, ::report,
                    onRequest = ::clearMessage)
                RowActions {
                    PoemButton(stringResource(R.string.acct_password_change), {
                        if (newPassword != newPassword2) {
                            message = context.getString(R.string.acct_password_mismatch); isError = true
                        } else act {
                            hub.changePassword(me.username, oldPassword, newPassword, passwordProof)
                            emailEpoch++
                            oldPassword = ""; newPassword = ""; newPassword2 = ""
                            ok(context.getString(R.string.acct_password_changed))
                        }
                    }, size = ButtonSize.Small, enabled = !busy && me.emailVerified && oldPassword.isNotEmpty() && validNewAccountPassword(newPassword) && newPassword == newPassword2 && passwordProof != null)
                }
            }
            }

            if (page == AccountPage.TwoFactor) {
            GroupLabel(stringResource(R.string.acct_2fa_section))
            if (!me.emailVerified) EmailBindingRequired { navigate(AccountPage.Email) }
            GroupCard {
                ListRow(null, stringResource(R.string.acct_2fa_section), first = true) {
                    RowValue(stringResource(if (me.totpEnabled) R.string.acct_2fa_on else R.string.acct_2fa_off), if (me.totpEnabled) ValueTone.Ok else ValueTone.Plain)
                    if (me.totpEnabled && !disablingTotp) TextButton({ disablingTotp = true; totpCode = "" }, enabled = !busy && me.emailVerified) {
                        Text(stringResource(R.string.acct_2fa_disable))
                    }
                }
                val pending = setup
                if (!me.totpEnabled && pending == null) {
                    RowActions {
                        PoemButton(stringResource(R.string.acct_2fa_setup), {
                            act { setup = hub.accountCall { it.setupTwoFactor() }; totpCode = "" }
                        }, size = ButtonSize.Small, enabled = !busy && me.emailVerified)
                    }
                }
                if (pending != null && !me.totpEnabled) {
                    ListRow(null, stringResource(R.string.acct_2fa_secret), pending.secret) {
                        PoemButton(stringResource(R.string.acct_copy), { copy(context, pending.secret) }, kind = ButtonKind.Tonal, size = ButtonSize.Small)
                    }
                    if (pending.otpauthUrl.isNotBlank()) ListRow(null, stringResource(R.string.acct_2fa_url), pending.otpauthUrl) {
                        PoemButton(stringResource(R.string.acct_copy), { copy(context, pending.otpauthUrl) }, kind = ButtonKind.Tonal, size = ButtonSize.Small)
                    }
                }
                if (me.totpEnabled && disablingTotp) FooterNote(stringResource(R.string.security_disable_totp_hint))
                if (pending != null || disablingTotp) {
                    EmailCodeField("2fa:${me.totpEnabled}:$emailEpoch", !busy && me.emailVerified,
                        { hub.accountCall { it.requestEmailCode(if (me.totpEnabled) "disable-2fa" else "enable-2fa") } }, { twoFactorProof = it }, ::report,
                        onRequest = ::clearMessage)
                    InputRow(
                        stringResource(R.string.acct_2fa_code), totpCode, { totpCode = it.filter(Char::isDigit).take(6) },
                        stringResource(R.string.acct_2fa_code), keyboard = KeyboardType.NumberPassword,
                    )
                    RowActions {
                        if (me.totpEnabled) {
                            PoemButton(stringResource(R.string.acct_2fa_disable), {
                                act {
                                    hub.accountCall { it.disableTwoFactor(totpCode, twoFactorProof) }
                                    emailEpoch++
                                    totpCode = ""; setup = null; disablingTotp = false
                                    fill(hub.accountCall { it.me() })
                                    ok(context.getString(R.string.acct_2fa_disabled_done))
                                }
                            }, size = ButtonSize.Small, enabled = !busy && totpCode.length == 6 && twoFactorProof != null)
                        } else {
                            PoemButton(stringResource(R.string.acct_2fa_enable), {
                                act {
                                    hub.accountCall { it.enableTwoFactor(totpCode, twoFactorProof) }
                                    emailEpoch++
                                    totpCode = ""; setup = null
                                    fill(hub.accountCall { it.me() })
                                    ok(context.getString(R.string.acct_2fa_enabled_done))
                                }
                            }, size = ButtonSize.Small, enabled = !busy && totpCode.length == 6 && twoFactorProof != null)
                        }
                    }
                    RowActions {
                        TextButton({ setup = null; disablingTotp = false; totpCode = "" }, enabled = !busy) {
                            Text(stringResource(R.string.acct_cancel))
                        }
                    }
                }
            }
            }

            if (page == AccountPage.Devices) {
            GroupLabel(stringResource(R.string.acct_devices_section))
            if (devicesLoading) Text(stringResource(R.string.acct_loading), style = PoemType.Caption, color = c.ink2)
            if (devicesFailed) PoemButton(stringResource(R.string.acct_retry), { deviceRefresh++ }, enabled = !devicesLoading)
            GroupCard {
                if (devices.isEmpty() && !devicesLoading && !devicesFailed) ListRow(null, stringResource(R.string.acct_devices_empty), first = true)
                devices.forEachIndexed { i, d ->
                    ListRow(
                        null, d.name.ifBlank { d.platform },
                        stringResource(R.string.acct_device_line, d.platform, d.ip ?: "-"),
                        first = i == 0,
                        detail = stringResource(R.string.acct_device_seen, formatTime(context, d.lastSeenAt ?: d.lastLoginAt)),
                    ) {
                        if (d.current) RowValue(stringResource(R.string.acct_device_current), ValueTone.Ok)
                        else PoemButton(stringResource(R.string.acct_device_remove), { removing = d }, kind = ButtonKind.Text, size = ButtonSize.Small, enabled = !busy)
                    }
                }
            }
            FooterNote(me.deviceId?.let { "ID " + it } ?: "")
            }
        }
    }
    }

    removing?.let { d ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text(d.name.ifBlank { d.platform }) },
            confirmButton = {
                TextButton({
                    removing = null
                    act {
                        hub.accountCall { it.removeDevice(d.id) }
                        devices = hub.accountCall { it.devices() }
                        ok(context.getString(R.string.acct_device_removed))
                    }
                }) { Text(stringResource(R.string.acct_device_remove)) }
            },
            dismissButton = { TextButton({ removing = null }) { Text(stringResource(R.string.acct_cancel)) } },
        )
    }
    if (confirmLogout) {
        AlertDialog(
            onDismissRequest = { confirmLogout = false },
            text = { Text(stringResource(R.string.acct_logout_confirm)) },
            confirmButton = {
                TextButton({
                    if (busy) return@TextButton
                    confirmLogout = false
                    busy = true
                    scope.launch {
                        try {
                            hub.signOut()
                        } catch (e: CancellationException) {
                            throw e
                        } catch (_: Exception) {
                            // 本地会话已清除，服务器暂时不可达也应回到登录页。
                        }
                        onSignedOut()
                    }
                }) { Text(stringResource(R.string.acct_logout)) }
            },
            dismissButton = { TextButton({ confirmLogout = false }) { Text(stringResource(R.string.acct_cancel)) } },
        )
    }
    if (showRecoveryCode) {
        // Computed locally from the in-memory secret; never uploaded, never logged.
        val code = remember {
            hub.account?.let { acc ->
                val master = jensen.poem.happy.crypto.decodeBase64(acc.secret, jensen.poem.happy.crypto.Base64Variant.Url)
                try { jensen.poem.happy.link.recoveryCode(master) } finally { master.fill(0) }
            }.orEmpty()
        }
        AlertDialog(
            onDismissRequest = { showRecoveryCode = false },
            title = { Text(stringResource(R.string.acct_recovery_code_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(stringResource(R.string.acct_recovery_code_body))
                    androidx.compose.foundation.text.selection.SelectionContainer { Text(code, style = PoemType.Caption) }
                }
            },
            confirmButton = { TextButton({ copy(context, code) }) { Text(stringResource(R.string.acct_recovery_code_copy)) } },
            dismissButton = { TextButton({ showRecoveryCode = false }) { Text(stringResource(R.string.acct_recovery_code_close)) } },
        )
    }
}

private fun formatTime(context: Context, millis: Long?): String =
    if (millis == null || millis <= 0) "-"
    else DateUtils.formatDateTime(context, millis, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_SHOW_YEAR)

private fun copy(context: Context, text: String) {
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("poem", text))
    Toast.makeText(context, context.getString(R.string.acct_copied), Toast.LENGTH_SHORT).show()
}
