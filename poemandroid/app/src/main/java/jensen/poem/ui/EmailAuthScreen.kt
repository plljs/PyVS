package jensen.poem.ui

import android.widget.Toast
import android.os.SystemClock
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.happy.link.EmailProof
import jensen.poem.happy.link.EmailChallenge
import jensen.poem.happy.link.RelayException
import jensen.poem.happy.link.validAccountEmail
import jensen.poem.happy.link.validNewAccountPassword
import jensen.poem.ui.components.*
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Reset proof whenever its account, address or purpose changes. Codes stay only in memory. */
@Composable
internal fun EmailCodeField(
    identity: String,
    enabled: Boolean,
    send: suspend () -> EmailChallenge,
    onProof: (EmailProof?) -> Unit,
    onError: (Exception) -> Unit,
    label: String = stringResource(R.string.email_auth_code),
    onRequest: () -> Unit = {},
) {
    var id by remember(identity) { mutableStateOf<String?>(null) }
    var code by remember(identity) { mutableStateOf("") }
    var sending by remember(identity) { mutableStateOf(false) }
    var sendFailed by remember(identity) { mutableStateOf(false) }
    var retryAt by remember(identity) { mutableStateOf(0L) }
    var expiresAt by remember(identity) { mutableStateOf(0L) }
    var now by remember(identity) { mutableStateOf(SystemClock.elapsedRealtime()) }
    val scope = rememberCoroutineScope()
    val currentIdentity by rememberUpdatedState(identity)
    LaunchedEffect(identity, id, code, now) { onProof(id?.let { EmailProof(it, code) }?.takeIf { code.length == 6 && now < expiresAt }) }
    LaunchedEffect(identity) {
        while (true) { delay(1000); now = SystemClock.elapsedRealtime() }
    }
    val cooldown = ((retryAt - now + 999L) / 1000L).coerceAtLeast(0L).toInt()
    Column {
        InputRow(label, code, { if (enabled && !sending && id != null && now < expiresAt) code = it.filter { c -> c in '0'..'9' }.take(6) }, label, keyboard = KeyboardType.NumberPassword)
        RowActions {
            PoemButton(if (sending) stringResource(R.string.email_auth_sending) else if (cooldown > 0) stringResource(R.string.email_auth_resend, cooldown) else stringResource(R.string.email_auth_send), {
                val requestedIdentity = identity
                if (sending || SystemClock.elapsedRealtime() < retryAt) return@PoemButton
                onRequest()
                sendFailed = false
                sending = true
                scope.launch {
                    try {
                        val received = send()
                        if (currentIdentity == requestedIdentity) {
                            id = received.challengeId; code = ""; onProof(null)
                            now = SystemClock.elapsedRealtime()
                            retryAt = now + received.retryAfter * 1000L
                            // expiresIn already excludes the server's SMTP processing time.
                            expiresAt = now + received.expiresIn * 1000L
                        }
                    }
                    catch (e: CancellationException) { throw e }
                    catch (e: Exception) {
                        if (currentIdentity == requestedIdentity) {
                            sendFailed = true
                            val retry = (e as? RelayException)?.retryAfter
                                ?: if ((e as? RelayException)?.status == 429) 60 else 0
                            now = SystemClock.elapsedRealtime(); retryAt = now + retry * 1000L
                            onError(e)
                        }
                    }
                    finally { if (currentIdentity == requestedIdentity) sending = false }
                }
            }, size = ButtonSize.Small, enabled = enabled && !sending && cooldown == 0)
        }
        // A previous challenge may remain usable after a failed resend, but it
        // must not make the latest failed/pending request look successful.
        if (id != null && !sending && !sendFailed) Text(stringResource(if (now >= expiresAt) R.string.email_auth_expired else R.string.email_auth_sent), style = PoemType.Caption)
    }
}

@Composable
internal fun EmailResetScreen(hub: ComputerHub, server: String, onBack: () -> Unit) {
    androidx.activity.compose.BackHandler(onBack = onBack)
    var email by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var confirm by remember { mutableStateOf("") }
    var proof by remember { mutableStateOf<EmailProof?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    fun report(e: Exception) { error = (e as? RelayException)?.let { AccountErrors.message(it) } ?: UserFacingError.message(e) }
    SubPage(stringResource(R.string.email_auth_forgot), onBack, modifier = Modifier.imePadding()) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(stringResource(R.string.email_auth_reset_hint), style = PoemType.Caption, color = PoemTheme.colors.ink2)
            InputRow(stringResource(R.string.acct_email), email, { if (!busy) { email = it.take(128); error = null } }, "", keyboard = KeyboardType.Email)
            EmailCodeField("$server:reset:$email", !busy && validAccountEmail(email),
                { hub.requestEmailCode(server, email, "reset-password") }, { proof = it }, ::report,
                onRequest = { error = null })
            InputRow(stringResource(R.string.acct_new_password), password, { if (!busy) password = it }, "", secret = true)
            InputRow(stringResource(R.string.acct_new_password2), confirm, { if (!busy) confirm = it }, "", secret = true)
            if (confirm.isNotEmpty() && password != confirm) Text(stringResource(R.string.acct_password_mismatch), color = PoemTheme.colors.bad, style = PoemType.Caption)
            error?.let { Text(it, color = PoemTheme.colors.bad, style = PoemType.Caption) }
            PoemButton(stringResource(R.string.email_auth_reset), {
                val current = proof ?: return@PoemButton
                busy = true
                scope.launch {
                    try {
                        hub.resetPasswordByEmail(server, email, password, current)
                        password = ""; confirm = ""
                        Toast.makeText(context, context.getString(R.string.email_auth_reset_done), Toast.LENGTH_LONG).show()
                        onBack()
                    } catch (e: CancellationException) { throw e }
                    catch (e: Exception) { report(e) }
                    finally { busy = false }
                }
            }, Modifier.fillMaxWidth(), enabled = !busy && validAccountEmail(email) && proof != null && validNewAccountPassword(password) && password == confirm)
        }
    }
}
