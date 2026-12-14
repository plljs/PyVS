package jensen.poem.personal.ui

import jensen.poem.ui.theme.PoemTheme

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import jensen.poem.R
import androidx.compose.ui.unit.dp
import jensen.poem.personal.PersonalReplayFrame
import jensen.poem.personal.PersonalRuntime
import jensen.poem.ui.components.ActivitySizedDialog
import jensen.poem.ui.components.BarIconButton
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemAppTheme
import jensen.poem.ui.theme.PoemType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import jensen.poem.chat.ui.ZoomableFrame
import jensen.poem.memory.ui.Row

@Composable
internal fun PersonalReplayDialog(
    runtime: PersonalRuntime,
    conversationId: String,
    isLive: Boolean,
    initialFrame: Bitmap?,
    onDismiss: () -> Unit,
) {
    val liveFrames = remember(runtime, conversationId) { runtime.phonePreview(listOf(conversationId)) }
    val liveFrame by produceState(initialFrame, liveFrames, isLive) {
        if (isLive) liveFrames.collect { preview ->
            preview?.frame?.takeUnless { it.isRecycled }?.let { value = it }
        }
    }
    val frames by produceState<List<PersonalReplayFrame>?>(null, runtime, conversationId, isLive) {
        do {
            value = runtime.replayFrames(conversationId)
            if (isLive) delay(1_000)
        } while (isLive)
    }
    PersonalPreviewPlayer(frames, liveFrame, isLive, onDismiss)
}

@Composable
internal fun PersonalPreviewPlayer(
    frames: List<PersonalReplayFrame>?,
    liveFrame: Bitmap?,
    isLive: Boolean,
    onDismiss: () -> Unit,
) {
    val c = PoemTheme.colors
    val recorded = frames.orEmpty()
    val first = recorded.firstOrNull()?.atMs ?: 0L
    val duration = recorded.lastOrNull()?.let { it.atMs - first } ?: 0L
    // A null position follows the latest frame as the recording grows.
    var seekPosition by remember { mutableStateOf<Long?>(null) }
    var playing by remember { mutableStateOf(false) }
    val position = seekPosition?.coerceIn(0, duration) ?: duration
    LaunchedEffect(playing, duration) {
        while (playing) {
            delay(100)
            val next = (seekPosition ?: duration) + 100
            if (next >= duration) {
                seekPosition = null
                playing = false
            } else {
                seekPosition = next
            }
        }
    }
    val latestFrame = liveFrame?.takeUnless { it.isRecycled }
    val showLive = isLive && seekPosition == null && latestFrame != null
    val file = if (showLive) null else {
        val index = recorded.binarySearchBy(first + position) { it.atMs }
        recorded.getOrNull(if (index >= 0) index else -index - 2)?.file
    }
    val recordedFrame by produceState<Bitmap?>(null, file) {
        if (file != null) value = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(file.path) }
    }
    val image = if (showLive) latestFrame else recordedFrame ?: latestFrame
    ActivitySizedDialog(onDismiss) { safeArea ->
        Column(Modifier.fillMaxSize().background(c.bg).then(safeArea).padding(12.dp)
            .testTag("personal-replay-dialog")) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.personal_replay_title), style = PoemType.Title, color = c.ink)
                BarIconButton(PoemIcons.Close, stringResource(R.string.personal_replay_close), onDismiss)
            }
            Box(Modifier.weight(1f).fillMaxWidth().clipToBounds().testTag("personal-preview-image"), contentAlignment = Alignment.Center) {
                if (image != null) {
                    ZoomableFrame(image, stringResource(if (showLive) R.string.personal_replay_live_screen else R.string.personal_replay_recorded_screen), Modifier.fillMaxSize())
                } else {
                    Text(stringResource(if (frames == null || isLive || file != null) R.string.personal_replay_loading else R.string.personal_replay_empty),
                        style = PoemType.Body, color = c.ink2)
                }
            }
            Slider(
                value = if (duration > 0) position.toFloat() else 1f,
                onValueChange = { target ->
                    playing = false
                    seekPosition = if (target >= duration.toFloat()) null else target.toLong()
                },
                modifier = Modifier.testTag("personal-preview-timeline"),
                valueRange = 0f..duration.coerceAtLeast(1).toFloat(),
                enabled = duration > 0,
            )
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                if (isLive && seekPosition == null) {
                    Text(stringResource(R.string.personal_replay_live), Modifier.padding(horizontal = 12.dp), style = PoemType.Hint, color = c.accent)
                } else {
                    TextButton(enabled = duration > 0, onClick = {
                        if (position >= duration) seekPosition = 0
                        playing = !playing
                    }) { Text(stringResource(if (playing) R.string.personal_replay_pause else R.string.personal_replay_play)) }
                }
                Text("${replayTime(position)} / ${replayTime(duration)}", style = PoemType.Hint, color = c.ink2)
                if (isLive && seekPosition != null) {
                    TextButton(onClick = { playing = false; seekPosition = null }) { Text(stringResource(R.string.personal_replay_return_live)) }
                }
            }
        }
    }
}

private fun replayTime(ms: Long): String {
    val seconds = ms / 1_000
    return "${seconds / 60}:${(seconds % 60).toString().padStart(2, '0')}"
}
