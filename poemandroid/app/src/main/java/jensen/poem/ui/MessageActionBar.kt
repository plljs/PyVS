package jensen.poem.ui

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import kotlinx.coroutines.delay
import jensen.poem.chat.ui.copyMessage

/** Visible message actions; copying remains available when the computer is offline. */
@Composable
internal fun MessageActionBar(
    text: String,
    enabled: Boolean = true,
    onRegenerate: (() -> Unit)? = null,
    onFork: (() -> Unit)? = null,
    onRollback: (() -> Unit)? = null,
) {
    val context = LocalContext.current
    var copied by remember(text) { mutableStateOf(false) }
    LaunchedEffect(copied) { if (copied) { delay(1800); copied = false } }
    Row {
        if (text.isNotBlank()) MessageAction(
            if (copied) PoemIcons.Check else PoemIcons.Copy,
            stringResource(if (copied) R.string.chat_copied else R.string.chat_copy), true,
        ) { copyMessage(context, text); copied = true }
        onRegenerate?.let { MessageAction(PoemIcons.Refresh, stringResource(R.string.chat_regenerate), enabled, it) }
        onFork?.let { MessageAction(PoemIcons.Route, stringResource(R.string.computer_chat_fork), enabled, it) }
        onRollback?.let { MessageAction(PoemIcons.Rewind, stringResource(R.string.computer_chat_rollback), enabled, it) }
    }
}

@Composable
private fun MessageAction(icon: ImageVector, label: String, enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(44.dp)) {
        Icon(icon, label, Modifier.size(19.dp), tint = PoemTheme.colors.ink3.copy(alpha = if (enabled) 1f else 0.35f))
    }
}
