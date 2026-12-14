package jensen.poem.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import jensen.poem.R
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * 围栏代码块:顶上一行(语言 + 复制),等宽字体,横向滚动不换行,
 * 超过 [LinkKinds.COLLAPSE_LINES] 行默认只露出开头几行,点"展开"看全部。
 */
@Composable
fun CodeBlockView(info: String, code: String, style: TextStyle, modifier: Modifier = Modifier) {
    val c = PoemTheme.colors
    val context = LocalContext.current
    val collapsible = remember(code) { LinkKinds.collapsible(code) || code.length > 6_000 }
    var expanded by remember(code) { mutableStateOf(false) }
    val shown = if (collapsible && !expanded) remember(code) { LinkKinds.preview(code).take(6_000) } else code
    val highlighted by produceState(androidx.compose.ui.text.AnnotatedString(shown), shown, info, c) {
        value = withContext(Dispatchers.Default) { CodeHighlight.render(shown, info.substringBefore(' ').lowercase(), c) }
    }
    Column(modifier.fillMaxWidth().background(c.fill, RoundedCornerShape(10.dp))) {
        Row(Modifier.fillMaxWidth().padding(start = 11.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Text(info.substringBefore(' '), style = PoemType.Hint, color = c.ink3, maxLines = 1)
            Text(
                stringResource(R.string.chat_copy),
                Modifier.clickable { LinkActions.copy(context, code) }.padding(horizontal = 8.dp, vertical = 8.dp),
                style = PoemType.Hint, color = c.accent,
            )
        }
        Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 11.dp, end = 11.dp, bottom = 9.dp)) {
            SelectionContainer {
                Text(if (highlighted.text == shown) highlighted else androidx.compose.ui.text.AnnotatedString(shown), style = style.copy(fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 19.sp), softWrap = false)
            }
        }
        if (collapsible) Text(
            if (expanded) stringResource(R.string.collapse) else stringResource(R.string.code_show_all, LinkKinds.lineCount(code)),
            Modifier.fillMaxWidth().clickable { expanded = !expanded }.padding(horizontal = 11.dp, vertical = 8.dp),
            style = PoemType.Hint, color = c.accent,
        )
    }
}
