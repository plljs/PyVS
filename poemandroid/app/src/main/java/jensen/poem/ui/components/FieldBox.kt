package jensen.poem.ui.components

import jensen.poem.ui.theme.PoemTheme

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.delay

/**
 * 登录表单用的输入框:一个看得见的圆角框(底色 + 边框),聚焦时边框变成强调色。
 * 标题在框上方(小字),不占用左侧宽度,所以不会把输入区挤窄。
 *
 * 聚焦时主动把整个框滚进可视区:输入法弹出会让可用高度变小,系统不会自动替 Compose 的滚动容器做这件事,
 * 所以这里等键盘动画结束(约 250ms)后请求一次 bringIntoView,避免焦点框被键盘盖住。
 */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun FieldBox(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    keyboard: KeyboardType = KeyboardType.Text,
    secret: Boolean = false,
    imeAction: ImeAction = ImeAction.Next,
    onDone: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    val c = PoemTheme.colors
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val requester = remember { BringIntoViewRequester() }
    LaunchedEffect(focused) {
        if (focused) {
            delay(280)
            requester.bringIntoView()
        }
    }
    Column(modifier.fillMaxWidth().bringIntoViewRequester(requester), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(label, style = PoemType.Caption, color = if (focused) c.accent else c.ink2)
        Row(
            Modifier.fillMaxWidth()
                .background(c.fill, RoundedCornerShape(10.dp))
                .border(BorderStroke(if (focused) 1.5.dp else 1.dp, if (focused) c.accent else c.hair), RoundedCornerShape(10.dp))
                .heightIn(min = 44.dp)
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.weight(1f)) {
                if (value.isEmpty()) Text(placeholder, style = PoemType.Body, color = c.ink3, maxLines = 1)
                BasicTextField(
                    value, onChange, Modifier.fillMaxWidth().keepsKeyboard(), singleLine = true,
                    interactionSource = source,
                    textStyle = PoemType.Body.copy(color = c.ink),
                    cursorBrush = SolidColor(c.accent),
                    keyboardOptions = KeyboardOptions(keyboardType = keyboard, autoCorrectEnabled = false, imeAction = imeAction),
                    keyboardActions = KeyboardActions(onDone = { onDone?.invoke() }),
                    visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
                )
            }
            if (trailing != null) Box(Modifier.padding(start = 8.dp)) { trailing() }
        }
    }
}
