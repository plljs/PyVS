package jensen.poem.settings.ui

import androidx.annotation.PluralsRes
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.i18n.trPlural
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemDialog
import jensen.poem.ui.components.RadioRow
import jensen.poem.ui.components.RowChevron
import jensen.poem.ui.components.RowValue
import jensen.poem.ui.theme.PoemIcons

/** 只认几档的设置(沙箱时长、上传体积、工作区空间等):一行显示当前档位,点开单选;没有「不限制」。 */
@Composable
internal fun TierSettingRow(
    @StringRes title: Int,
    @StringRes description: Int,
    tiers: List<Int>,
    @PluralsRes label: Int,
    current: Int,
    onPick: (Int) -> Unit,
) {
    var editing by remember { mutableStateOf(false) }
    ListRow(PoemIcons.Clock, stringResource(title), onClick = { editing = true }) {
        RowValue(trPlural(label, current))
        RowChevron()
    }
    if (editing) PoemDialog(
        onDismissRequest = { editing = false },
        title = { Text(stringResource(title)) },
        text = {
            Column {
                Text(stringResource(description), Modifier.padding(bottom = 8.dp))
                tiers.forEachIndexed { i, value ->
                    RadioRow(trPlural(label, value), selected = current == value, onClick = { onPick(value); editing = false }, first = i == 0)
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = { editing = false }) { Text(stringResource(R.string.cancel)) } },
    )
}
