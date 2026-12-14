package jensen.poem.chat.ui

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import jensen.poem.ui.theme.PoemShapes
import jensen.poem.ui.theme.PoemType
import jensen.poem.ui.theme.WordmarkWeight

/** 跳转目标行高亮停留多久(毫秒)。 */
internal const val JUMP_HIGHLIGHT_MS = 1_800L

/** 竖线的位置(从左边算起);步骤点、转圈的中心都在这条线上。 */
internal val StepRail = 8.dp

/** 输入栏外壳的左右留白;空态的推荐卡片也按它和输入框左右对齐。 */
internal val ComposerInset = 12.dp

internal val FileTileShape = PoemShapes.Tile
internal val EmptyLead = PoemType.Value
internal val BubbleText = PoemType.Body
/** 回答:正文字号,两端对齐(中文整段行尾整齐,最后一行除外)。 */
internal val AnswerText = PoemType.Body.copy(textAlign = TextAlign.Justify)
internal val NowText = PoemType.Value
internal val TurnNameText = PoemType.Label.copy(fontWeight = WordmarkWeight)
internal val ClockText = PoemType.Hint.copy(fontFeatureSettings = "tnum")
internal val StepText = PoemType.Caption
internal val StepCurrentText = PoemType.Caption.copy(fontWeight = FontWeight.Medium)
/** 插话收成的小字:14sp,比正文淡一点点。 */
internal val SupplementText = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Normal)
/** 干活中插话的右侧胶囊:比用户气泡小一圈,右下尾角。 */
internal val SteerPillShape = RoundedCornerShape(14.dp, 14.dp, 5.dp, 14.dp)
internal val NoteText = PoemType.Hint
internal val DoneText = PoemType.Caption
internal val NeedTitle = PoemType.Value.copy(fontWeight = FontWeight.SemiBold)
internal val CardBody = PoemType.Body
private val PillText = PoemType.Caption
private val ChipText = PoemType.Hint.copy(fontWeight = FontWeight.Medium)
internal val FileName = PoemType.Body.copy(fontWeight = FontWeight.Medium)
internal val FileMeta = PoemType.Hint
