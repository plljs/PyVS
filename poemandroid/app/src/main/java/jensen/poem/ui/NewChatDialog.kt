package jensen.poem.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import jensen.poem.R
import jensen.poem.computer.ComputerHub
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/**
 * 新建电脑对话:先问用哪个工作目录——「使用默认目录」直接开,或「选择目录」浏览电脑上的目录
 * (从盘符起一层层点进去)再确认。[onPick] 收到 null 表示用默认目录,否则是电脑上的绝对路径。
 */
@Composable
internal fun NewChatDialog(hub: ComputerHub, onPick: (String?) -> Unit, onDismiss: () -> Unit) {
    var browsing by remember { mutableStateOf(false) }
    if (!browsing) {
        AlertDialog(
            onDismissRequest = onDismiss,
            title = { Text(stringResource(R.string.newchat_title)) },
            text = {
                Column {
                    Text(stringResource(R.string.newchat_body), style = PoemType.Body, color = PoemTheme.colors.ink2)
                    Text(
                        stringResource(R.string.newchat_default),
                        Modifier.fillMaxWidth().clickable { onPick(null) }.padding(vertical = 14.dp),
                        style = PoemType.Body, color = PoemTheme.colors.accent,
                    )
                    Text(
                        stringResource(R.string.newchat_choose),
                        Modifier.fillMaxWidth().clickable { browsing = true }.padding(vertical = 14.dp),
                        style = PoemType.Body, color = PoemTheme.colors.accent,
                    )
                    val recent = remember { hub.recentDirs() }
                    if (recent.isNotEmpty()) {
                        Text(stringResource(R.string.newchat_recent), Modifier.padding(top = 8.dp, bottom = 2.dp), style = PoemType.Hint, color = PoemTheme.colors.ink3)
                        LazyColumn(Modifier.heightIn(max = 220.dp)) {
                            items(recent, key = { it }) { d ->
                                Text(
                                    "🕘 $d", Modifier.fillMaxWidth().clickable { onPick(d) }.padding(vertical = 10.dp),
                                    style = PoemType.Body, color = PoemTheme.colors.ink, maxLines = 2, overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            },
            confirmButton = {},
            dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.computer_cancel)) } },
        )
    } else {
        DirectoryBrowser(hub, onPick = { onPick(it) }, onBack = { browsing = false }, onDismiss = onDismiss)
    }
}

@Composable
private fun DirectoryBrowser(hub: ComputerHub, onPick: (String) -> Unit, onBack: () -> Unit, onDismiss: () -> Unit) {
    var path by remember { mutableStateOf("") }
    var parent by remember { mutableStateOf<String?>(null) }
    var dirs by remember { mutableStateOf<List<String>>(emptyList()) }
    var loading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    var target by remember { mutableStateOf("") }

    LaunchedEffect(target) {
        loading = true
        error = null
        try {
            val r = hub.callComputer("fs.list", buildJsonObject { put("path", target) })
            val err = (r["error"] as? JsonPrimitive)?.takeIf { it !is JsonNull }?.content
            if (err != null) {
                error = err
            } else {
                path = (r["path"] as? JsonPrimitive)?.content.orEmpty()
                parent = (r["parent"] as? JsonPrimitive)?.takeIf { it !is JsonNull }?.content
                dirs = (r["dirs"] as? JsonArray)?.mapNotNull { (it as? JsonPrimitive)?.content }.orEmpty()
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message ?: e.javaClass.simpleName
        }
        loading = false
    }

    fun label(full: String): String {
        val t = full.trimEnd('\\', '/')
        return if (t.endsWith(":")) full else t.substringAfterLast('\\').substringAfterLast('/').ifEmpty { full }
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.newchat_choose)) },
        text = {
            Column {
                Text(
                    path.ifEmpty { stringResource(R.string.newchat_drives) },
                    style = PoemType.Hint, color = PoemTheme.colors.ink3, maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
                if (path.isNotEmpty()) {
                    Text(
                        "⬆ " + stringResource(R.string.newchat_up),
                        Modifier.fillMaxWidth()
                            .clickable { target = if (parent.isNullOrEmpty() || parent == path) "" else parent!! }
                            .padding(vertical = 10.dp),
                        style = PoemType.Body, color = PoemTheme.colors.ink,
                    )
                }
                when {
                    loading -> Text(stringResource(R.string.cs_loading), Modifier.padding(vertical = 12.dp), style = PoemType.Hint, color = PoemTheme.colors.ink3)
                    error != null -> Text(error!!, Modifier.padding(vertical = 12.dp), style = PoemType.Hint, color = PoemTheme.colors.ink3)
                    dirs.isEmpty() -> Text(stringResource(R.string.newchat_no_subdirs), Modifier.padding(vertical = 12.dp), style = PoemType.Hint, color = PoemTheme.colors.ink3)
                    else -> LazyColumn(Modifier.heightIn(max = 320.dp)) {
                        items(dirs, key = { it }) { d ->
                            Text(
                                "📁 " + label(d),
                                Modifier.fillMaxWidth().clickable { target = d }.padding(vertical = 10.dp),
                                style = PoemType.Body, color = PoemTheme.colors.ink, maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = path.isNotEmpty() && !loading, onClick = { onPick(path) }) { Text(stringResource(R.string.newchat_use_this)) }
        },
        dismissButton = {
            Row {
                TextButton(onClick = onBack) { Text(stringResource(R.string.newchat_back)) }
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.computer_cancel)) }
            }
        },
    )
}
