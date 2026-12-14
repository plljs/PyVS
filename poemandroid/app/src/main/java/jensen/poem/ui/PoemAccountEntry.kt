package jensen.poem.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.getValue
import androidx.compose.runtime.collectAsState
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.ui.components.DirectionalIcon
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType

/** 侧栏和设置共用的账号入口，未登录时明确展示登录操作。 */
@Composable
internal fun PoemAccountCard(signedIn: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val c = PoemTheme.colors
    val shape = RoundedCornerShape(16.dp)
    Row(
        modifier.fillMaxWidth().clip(shape)
            .background(if (signedIn) c.surface else c.accentSoft)
            .border(1.dp, if (signedIn) c.edge else c.accent.copy(alpha = 0.25f), shape)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(14.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(40.dp).background(c.accent, CircleShape), contentAlignment = Alignment.Center) {
            Icon(PoemIcons.Key, null, Modifier.size(21.dp), tint = c.onAccent)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(if (signedIn) R.string.poem_account_mine else R.string.poem_account_sign_in),
                style = PoemType.BodyStrong, color = if (signedIn) c.ink else c.accent)
            Text(stringResource(if (signedIn) R.string.poem_account_signed_in_hint else R.string.poem_account_sign_in_hint),
                style = PoemType.Caption, color = c.ink2, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        DirectionalIcon(PoemIcons.Chevron, null, Modifier.size(16.dp), tint = c.accent)
    }
}

/** Circular account entry; the label remains available to screen readers. */
@Composable
internal fun PoemAccountButton(signedIn: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val c = PoemTheme.colors
    val hub = (androidx.compose.ui.platform.LocalContext.current.applicationContext as jensen.poem.PoemApp).computers
    val profile by hub.profile.collectAsState()
    androidx.compose.runtime.LaunchedEffect(signedIn, hub.account?.token) {
        if (signedIn && profile == null) {
            try { hub.accountCall { it.me() } }
            catch (e: kotlinx.coroutines.CancellationException) { throw e }
            catch (_: Exception) { /* Keep the neutral avatar available while offline. */ }
        }
    }
    val bitmap = androidx.compose.runtime.remember(profile?.avatar) { AvatarImage.decode(profile?.avatar) }
    val name = profile?.nickname?.takeIf { it.isNotBlank() } ?: profile?.username.orEmpty()
    val label = stringResource(if (signedIn) R.string.acct_title else R.string.account_login_title)
    androidx.compose.material3.IconButton(onClick, modifier.size(48.dp).testTag("home-account")
        .semantics { contentDescription = label }) {
        Box(Modifier.size(38.dp).clip(androidx.compose.foundation.shape.CircleShape)
            .background(c.accentSoft).border(1.dp, c.hair, androidx.compose.foundation.shape.CircleShape),
            contentAlignment = Alignment.Center) {
            if (bitmap != null && signedIn) androidx.compose.foundation.Image(bitmap.asImageBitmap(), null,
                Modifier.size(38.dp), contentScale = androidx.compose.ui.layout.ContentScale.Crop)
            else if (signedIn && name.isNotBlank()) Text(name.take(1).uppercase(), style = PoemType.Label, color = c.accent)
            else Icon(PoemIcons.Key, null, Modifier.size(20.dp), tint = c.accent)
        }
    }
}
