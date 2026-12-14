package jensen.poem.task.ui

import jensen.poem.ui.theme.PoemTheme

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import jensen.poem.R
import jensen.poem.ui.components.*
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemAppTheme
import jensen.poem.ui.theme.PoemType
import jensen.poem.ui.theme.PoemRadius
import jensen.poem.ui.theme.PoemShapes
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import jensen.poem.memory.ui.Row
import jensen.poem.ui.MarkdownText
import jensen.poem.ui.Route

@Composable
internal fun TaskReportEntries(onReport: () -> Unit, onReplay: () -> Unit) {
    val c = PoemTheme.colors
    Column(Modifier.fillMaxWidth().padding(top = 16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(Modifier.fillMaxWidth().clip(PoemShapes.Card).background(c.surface)
            .clickable(onClick = onReport).padding(14.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Icon(PoemIcons.Doc, null, Modifier.size(26.dp), tint = c.accent)
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.report_title), style = PoemType.BodyStrong, color = c.ink)
                Text(stringResource(R.string.report_entry_hint), style = PoemType.Hint, color = c.ink2)
            }
            Icon(PoemIcons.Chevron, null, Modifier.size(16.dp), tint = c.ink3)
        }
        Row(Modifier.fillMaxWidth().clip(PoemShapes.Card).clickable(onClick = onReplay)
            .heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(PoemIcons.Route, null, Modifier.size(18.dp), tint = c.accent)
            Text(stringResource(R.string.playback_title), Modifier.weight(1f), style = PoemType.Caption, color = c.accent)
            Icon(PoemIcons.Chevron, null, Modifier.size(16.dp), tint = c.ink3)
        }
    }
}

@Stable
internal class ReportLoadState {
    var loaded by mutableStateOf(false)
    var report by mutableStateOf<TaskReport?>(null)
    var failed by mutableStateOf(false)
    var revision by mutableIntStateOf(0)
    fun refresh() { revision++ }
}

/** Poll only active/incompletely flushed runs and stop while the page is in the background. */
@Composable
internal fun rememberReport(vm: TaskReportViewModel): ReportLoadState {
    val state = remember(vm) { ReportLoadState() }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, state) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            if (event == androidx.lifecycle.Lifecycle.Event.ON_START) state.refresh()
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    val foreground by lifecycle.currentStateFlow.collectAsState()
    LaunchedEffect(vm, state.revision, foreground.isAtLeast(androidx.lifecycle.Lifecycle.State.STARTED)) {
        if (!foreground.isAtLeast(androidx.lifecycle.Lifecycle.State.STARTED)) return@LaunchedEffect
        var settling = 0
        do {
            var again = false
            try {
                val next = withContext(Dispatchers.IO) { vm.load() }
                state.report = next
                state.failed = false
                // A completed run can still have queued frames waiting for the disk writer.
                again = next?.header?.running == true || (next?.missingFrames ?: 0) > 0 && settling++ < 5
            } catch (e: kotlinx.coroutines.CancellationException) { throw e }
            catch (_: Exception) {
                state.failed = true
                again = state.report?.header?.running == true && settling++ < 5
            }
            finally { state.loaded = true }
            if (again) kotlinx.coroutines.delay(1_000)
        } while (again)
    }
    return state
}

@Composable
internal fun ReportRefresh(state: ReportLoadState) {
    BarIconButton(PoemIcons.Refresh, stringResource(R.string.replay_refresh), state::refresh)
}

@Composable
internal fun ReportNotice(state: ReportLoadState, empty: Int) {
    Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (!state.loaded) {
            CircularProgressIndicator(Modifier.size(28.dp), color = PoemTheme.colors.accent)
            Text(stringResource(R.string.replay_loading), style = PoemType.Caption, color = PoemTheme.colors.ink2)
        } else {
            Text(stringResource(if (state.failed) R.string.replay_load_failed else empty), style = PoemType.Body, color = PoemTheme.colors.ink2)
            TextButton(onClick = state::refresh) { Text(stringResource(R.string.replay_refresh)) }
        }
    }
}

@Composable
fun TaskReportScreen(vm: TaskReportViewModel, onBack: () -> Unit, onReplay: (Int?) -> Unit, onTimeline: () -> Unit) {
    BackHandler(onBack = onBack)
    val load = rememberReport(vm)
    val report = load.report
    val c = PoemTheme.colors
    PageBackground {
        Column(Modifier.fillMaxSize()) {
            TopBar(stringResource(R.string.report_title), PoemIcons.Back, onBack, stringResource(R.string.back),
                right = { ReportRefresh(load); ReportExportMenu(vm.runId, report) })
            val r = report
            if (r == null) {
                ReportNotice(load, R.string.timeline_expired)
            } else LazyColumn(Modifier.fillMaxSize().testTag("report-scroll"),
                contentPadding = PaddingValues(16.dp, 8.dp, 16.dp, WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding() + 20.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp)) {
                if (load.failed) item("load-failed") {
                    Text(stringResource(R.string.replay_load_failed), color = c.bad, style = PoemType.Caption)
                }
                if (r.header.running) item("running") { Text(stringResource(R.string.replay_running), style = PoemType.Caption, color = c.ink2) }
                item("document") {
                    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(PoemRadius.Bubble)).background(c.surface).padding(20.dp),
                        verticalArrangement = Arrangement.spacedBy(20.dp)) {
                        Text(r.header.goal, style = PoemType.Title.copy(fontWeight = FontWeight.Bold), color = c.ink)
                        Row(Modifier.fillMaxWidth().clip(PoemShapes.Tile).background(c.accentSoft).height(IntrinsicSize.Min), verticalAlignment = Alignment.CenterVertically) {
                            Box(Modifier.width(3.dp).fillMaxHeight().background(c.accent))
                            Text(r.header.outcome, Modifier.weight(1f).padding(12.dp), style = PoemType.Label, color = c.accent)
                            r.header.duration?.let { Text(it, Modifier.padding(end = 12.dp), style = PoemType.Hint, color = c.ink2) }
                        }
                        if (r.header.criteria.isNotEmpty()) Text(r.header.criteria.joinToString(" · "), style = PoemType.Caption, color = c.ink2)
                        if (r.answer.isBlank()) Text(stringResource(R.string.report_no_answer), style = PoemType.Body, color = c.ink2)
                        else MarkdownText(TaskReportExport.displayMarkdown(r.answer, r.header.goal), PoemType.Body.copy(color = c.ink, lineHeight = 25.sp), Modifier.fillMaxWidth(), reportStyle = true)
                    }
                }
                if (r.pages.isNotEmpty()) {
                    item("screens-heading") { Text(stringResource(R.string.report_screens), style = PoemType.BodyStrong, color = c.ink) }
                    itemsIndexed(r.pages, key = { _, p -> "page-${p.screenshotId}" }) { _, page ->
                        Row(Modifier.fillMaxWidth().clip(PoemShapes.Card).background(c.surface)
                            .clickable { onReplay(page.screenshotId) }.padding(12.dp), verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            StaticPlaybackImage(vm, page.screenshotId, Modifier.size(46.dp, 72.dp), load.revision)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(page.title, style = PoemType.BodyStrong, color = c.ink, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                Text(stringResource(R.string.report_view_step, page.stepIndex + 1), style = PoemType.Hint, color = c.ink2)
                            }
                            Icon(PoemIcons.Chevron, null, Modifier.size(14.dp), tint = c.ink3)
                        }
                    }
                }
                item("replay") { PoemButton(stringResource(R.string.playback_title), { onReplay(null) }, Modifier.fillMaxWidth(), kind = ButtonKind.Primary) }
                item("timeline") { PoemButton(stringResource(R.string.chat_view_process), onTimeline, Modifier.fillMaxWidth(), kind = ButtonKind.Tonal, size = ButtonSize.Small) }
                item("privacy") { Text(stringResource(R.string.report_local_note), style = PoemType.Hint, color = c.ink2) }
            }
        }
    }
}
