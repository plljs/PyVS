package jensen.poem.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import jensen.poem.R
import jensen.poem.ui.components.TopBar
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import jensen.poem.chat.ui.copyMessage

/** Frozen plain-text snapshot: selection never shifts as a streaming reply grows behind it. */
@Composable
internal fun MessageTextSelection(text: String, onDismiss: () -> Unit, onQuote: ((String) -> Unit)? = null) {
    val context = LocalContext.current
    var value by remember(text) { mutableStateOf(TextFieldValue(text, TextRange(0, text.length))) }
    val focus = remember { FocusRequester() }
    val selected = text.substring(value.selection.min, value.selection.max)
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Column(Modifier.fillMaxSize().background(PoemTheme.colors.bg).windowInsetsPadding(WindowInsets.navigationBars)) {
            TopBar(stringResource(R.string.chat_select_text), left = PoemIcons.Close,
                leftLabel = stringResource(R.string.message_selection_close), onLeft = onDismiss)
            Text(stringResource(R.string.message_selection_hint), Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
                style = PoemType.Caption, color = PoemTheme.colors.ink3)
            Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = { value = value.copy(selection = TextRange(0, text.length)); focus.requestFocus() }) {
                    Text(stringResource(R.string.message_select_all))
                }
                TextButton(modifier = Modifier.testTag("message-selection-copy"), enabled = selected.isNotEmpty(), onClick = { copyMessage(context, selected) }) {
                    Text(stringResource(R.string.message_copy_selection))
                }
                onQuote?.let { quote ->
                    TextButton(enabled = selected.isNotBlank(), onClick = { quote(selected); onDismiss() }) {
                        Text(stringResource(R.string.chat_quote))
                    }
                }
            }
            Box(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp)) {
                BasicTextField(
                    value = value,
                    onValueChange = { updated -> value = value.copy(selection = updated.selection) },
                    readOnly = true,
                    textStyle = PoemType.Body.copy(color = PoemTheme.colors.ink),
                    modifier = Modifier.fillMaxWidth().focusRequester(focus).testTag("message-selection-text"),
                )
            }
        }
        LaunchedEffect(text) { focus.requestFocus() }
    }
}
