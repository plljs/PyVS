package jensen.poem.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.happy.link.ComputerLink
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType

@Composable
internal fun ComputerAvailabilityNote(hub: ComputerHub, link: ComputerLink) {
    val refreshing by hub.refreshing.collectAsState()
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Text(stringResource(if (link == ComputerLink.Connecting) R.string.computer_presence_checking else R.string.computer_presence_offline), style = PoemType.Body, color = PoemTheme.colors.ink2)
        Text(stringResource(R.string.computer_presence_note), style = PoemType.Caption, color = PoemTheme.colors.ink3)
        PoemButton(stringResource(R.string.computer_presence_retry), hub::manualRefresh,
            kind = ButtonKind.Tonal, size = ButtonSize.Small, enabled = !refreshing)
    }
}
