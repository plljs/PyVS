package jensen.poem.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.happy.link.AccountProfile
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.RowChevron
import jensen.poem.ui.components.TileTone
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType

/** Account landing cards share the app's existing settings surfaces and typography. */
@Composable
internal fun AccountOverview(
    profile: AccountProfile,
    enabled: Boolean,
    onProfile: () -> Unit,
    onSecurity: () -> Unit,
    onDevices: () -> Unit,
    onLogout: () -> Unit,
) {
    val c = PoemTheme.colors
    val name = profile.nickname?.takeIf { it.isNotBlank() } ?: profile.username
    val avatar = remember(profile.avatar) { AvatarImage.decode(profile.avatar) }
    GroupCard {
        ListRow(
            null, stringResource(R.string.acct_user_info), name,
            first = true, detail = "@${profile.username}", onClick = onProfile.takeIf { enabled },
            leading = {
                Box(Modifier.size(52.dp).clip(CircleShape).background(c.neutralSoft), contentAlignment = Alignment.Center) {
                    if (avatar != null) Image(avatar.asImageBitmap(), null, Modifier.size(52.dp), contentScale = ContentScale.Crop)
                    else Text(name.take(1).uppercase(), style = PoemType.Title, color = c.ink)
                }
            },
        ) { RowChevron() }
    }
    GroupCard {
        ListRow(PoemIcons.Shield, stringResource(R.string.acct_security), stringResource(R.string.acct_security_hint),
            first = true, onClick = onSecurity.takeIf { enabled }) { RowChevron() }
    }
    GroupCard {
        ListRow(PoemIcons.Screens, stringResource(R.string.acct_devices_section), stringResource(R.string.acct_devices_hint),
            first = true, onClick = onDevices.takeIf { enabled }) { RowChevron() }
    }
    GroupCard {
        ListRow(PoemIcons.Power, stringResource(R.string.acct_logout), stringResource(R.string.acct_logout_hint),
            first = true, titleColor = c.bad, tone = TileTone.Bad, onClick = onLogout.takeIf { enabled })
    }
}

@Composable
internal fun EmailBindingRequired(onBind: () -> Unit) {
    Text(stringResource(R.string.email_auth_unverified), style = PoemType.Caption, color = PoemTheme.colors.ink2)
    PoemButton(stringResource(R.string.email_auth_bind), onBind, kind = ButtonKind.Tonal)
}
