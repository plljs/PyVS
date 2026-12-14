package jensen.poem.voicecall.ui

import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.isDisplayed
import androidx.compose.ui.test.printToString
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import jensen.poem.ChineseUi
import jensen.poem.calls.CallRealtimeSession
import jensen.poem.calls.VolcRealtimeEvent
import jensen.poem.calls.VolcRealtimeException
import jensen.poem.core.agent.TaskState
import jensen.poem.ui.theme.PoemAppTheme
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.voicecall.EndReason
import jensen.poem.voicecall.VoiceCallAudio
import jensen.poem.voicecall.VoiceCallAudioRoute
import jensen.poem.voicecall.VoiceCallError
import jensen.poem.voicecall.VoiceCallFeed
import jensen.poem.voicecall.VoiceCallRoute
import jensen.poem.voicecall.VoiceCallSession
import jensen.poem.voicecall.VoiceCallState
import jensen.poem.voicecall.VoiceCallTaskLauncher
import jensen.poem.voicecall.VoiceCallTranscript
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.ReceiveChannel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.rules.RuleChain
import jensen.poem.ui.ForegroundUiRule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * 通话页冒烟:假音频 + 假实时会话注入(参照 VoiceHoldTest 的手写 fake 模式),不用真麦克风、真服务。
 * 链:连接 → 听(电波形) → 播音动画 → 打断 → 挂断 → 重试 → 上限;权限拒绝 → 去设置;缺凭据 → 去配置。
 */
@RunWith(AndroidJUnit4::class)
class VoiceCallOverlayTest {

    @get:Rule(order = Int.MIN_VALUE) val chinese = ChineseUi()

    val compose = createAndroidComposeRule<ComponentActivity>()
    @get:Rule val ui: RuleChain = RuleChain.outerRule(ForegroundUiRule()).around(compose)

    private lateinit var scope: CoroutineScope

    @Before fun setUp() {
        // Match MainActivity's window configuration, including IME resize behavior.
        compose.runOnUiThread {
            compose.activity.enableEdgeToEdge()
            compose.activity.window.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        }
        scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    }

    @After fun tearDown() {
        scope.cancel()
    }

    /** 假音频设备:全绿通道,采集块由测试喂,记下打断/起停次数。 */
    private class FakeAudio : VoiceCallAudio {
        override val micSilenced = MutableStateFlow(false)
        private val capture = Channel<ShortArray>(Channel.UNLIMITED)
        override val captureChunks: ReceiveChannel<ShortArray> get() = capture
        @Volatile override var onFocusLost: (() -> Unit)? = null
        @Volatile var interruptCount = 0
        @Volatile var focusAbandons = 0

        fun offerChunk(amplitude: Short = 500) {
            check(capture.trySend(ShortArray(320) { amplitude }).isSuccess)
        }

        override fun isTelephonyBusy() = false
        override fun requestCallAudio() = true
        override fun abandonCallAudio() { focusAbandons++ }
        override fun startCapture(inputSource: Int) = true
        override fun stopCapture() {}
        override fun startPlayback() = true
        override suspend fun writePlayback(pcm: ByteArray, byteCount: Int) {}
        override fun interruptPlayback() { interruptCount++ }
        override fun stopPlayback() {}
    }

    /** 假实时会话:事件由测试喂;记下工具结果。 */
    private class FakeRealtime : CallRealtimeSession {
        private val incoming = Channel<VolcRealtimeEvent>(Channel.UNLIMITED)
        override val events: Flow<VolcRealtimeEvent> = flow { for (event in incoming) emit(event) }
        val toolResults = mutableListOf<Pair<String, JsonObject>>()

        fun emit(event: VolcRealtimeEvent) { check(incoming.trySend(event).isSuccess) }
        override fun sendPcm16(bytes: ByteArray, byteCount: Int) = true
        override fun sendGreeting(text: String) = true
        override fun setMuted(muted: Boolean) = true
        override fun sendToolResult(callId: String, result: JsonObject): Boolean {
            toolResults += callId to result
            return true
        }
        override fun close() {}
    }

    /** 一通假通话:真 session 接假设备;[connect] 决定连接成败(可多次,配合重试)。对话流按生产装配同样喂料。 */
    private inner class Call(
        val route: VoiceCallRoute,
        connect: suspend Call.(Int) -> CallRealtimeSession = { rt },
        timeLimitMs: Long = 600_000L,
    ) {
        val audio = FakeAudio()
        val rt = FakeRealtime()
        val feed = VoiceCallFeed()
        val transcript = VoiceCallTranscript(
            conversationId = { null },
            appendTurn = { _, _ -> },
        )
        val session = VoiceCallSession(
            scope = scope,
            audio = audio,
            foregroundResumed = MutableStateFlow(true),
            connect = { attempt -> connect(this@Call, attempt) },
            greeting = "你好",
            onVoiceRequest = { callId, text -> scope.launch { route.execute(callId, text) } },
            onBargeIn = route::onBargeIn,
            onUserTranscript = { text, isFinal ->
                feed.onUser(text, isFinal)
                if (isFinal) transcript.onUser(text)
            },
            onAssistantTranscript = { text, isFinal ->
                feed.onAssistant(text, isFinal)
                if (isFinal) transcript.onAssistant(text)
            },
            onAssistantDraft = feed::onAssistantDraft,
            timeLimitMs = timeLimitMs,
        )

        init {
            scope.launch { route.taskProgress.collect { progress -> feed.onTask(progress) } }
        }
    }

    private fun fakeRoute(
        flows: Map<String, MutableStateFlow<TaskState>> = emptyMap(),
        cancelled: MutableList<String> = mutableListOf(),
    ) = VoiceCallRoute(
        launcher = VoiceCallTaskLauncher { "conv-1" },
        runState = { flows[it] },
        sendResult = { _, _ -> },
        cancelTask = { id ->
            cancelled += id
            flows[id]?.value = TaskState.Cancelled
        },
    )

    private fun show(call: Call, onCollapse: () -> Unit = {}) {
        val audioRoute = VoiceCallAudioRoute(InstrumentationRegistry.getInstrumentation().targetContext)
        val holder = VoiceCallHolder(call.session, call.route, audioRoute, call.transcript, call.feed)
        compose.setContent {
            // State assertions do not need the perpetual decorative frame loop.
            PoemAppTheme(reduceMotion = true) { VoiceCallOverlay(holder, onCollapse) }
        }
    }

    private fun awaitState(session: VoiceCallSession, timeoutMs: Long = 5_000, pred: (VoiceCallState) -> Boolean) {
        val deadline = SystemClock.uptimeMillis() + timeoutMs
        while (!pred(session.state.value) && SystemClock.uptimeMillis() < deadline) Thread.sleep(20)
        assertTrue("state is ${session.state.value}", pred(session.state.value))
    }

    private fun awaitValue(timeoutMs: Long = 5_000, pred: () -> Boolean) {
        val deadline = SystemClock.uptimeMillis() + timeoutMs
        while (!pred() && SystemClock.uptimeMillis() < deadline) Thread.sleep(20)
        assertTrue(pred())
    }

    /** 等一个文本节点出现(对话流经 route→feed 异步更新,直接断言可能踩空)。 */
    private fun awaitText(text: String, timeoutMs: Long = 5_000) {
        try {
            compose.waitUntil(timeoutMs) { compose.onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty() }
        } catch (error: androidx.compose.ui.test.ComposeTimeoutException) {
            throw AssertionError("Missing '$text':\n" + compose.onAllNodes(isRoot(), useUnmergedTree = true).printToString(maxDepth = 20), error)
        }
    }

    private fun typeRequest(text: String) {
        val input = compose.onNodeWithTag("voicecall-input")
        val send = compose.onNodeWithTag("voicecall-send")
        input.performTextInput(text)
        try {
            // Android's IME animation runs outside the Compose test clock.
            var previousBounds: Pair<androidx.compose.ui.geometry.Rect, androidx.compose.ui.geometry.Rect>? = null
            var stableSince = SystemClock.uptimeMillis()
            compose.waitUntil(5_000) {
                val now = SystemClock.uptimeMillis()
                val bounds = input.fetchSemanticsNode().boundsInWindow to send.fetchSemanticsNode().boundsInWindow
                if (bounds != previousBounds || !input.isDisplayed() || !send.isDisplayed()) {
                    previousBounds = bounds
                    stableSince = now
                    false
                } else now - stableSince >= 500
            }
            input.assertTextEquals(text)
            send.performClick()
            input.assertTextEquals("")
        } catch (error: Throwable) {
            val context = InstrumentationRegistry.getInstrumentation().targetContext
            InstrumentationRegistry.getInstrumentation().uiAutomation.takeScreenshot()?.let { bitmap ->
                java.io.File(context.getExternalFilesDir(null), "voice-input-failure.png").outputStream().use {
                    bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it)
                }
                bitmap.recycle()
            }
            throw AssertionError("Typed request failed:\n" + compose.onAllNodes(isRoot(), useUnmergedTree = true).printToString(maxDepth = 20), error)
        }
    }

    /** 球的形态从 testTag 读(点阵球不再把英文枚举名读给 TalkBack)。 */
    private fun ballMode(): String? {
        for (mode in listOf("Web", "Globe", "Wave", "Orbits")) {
            if (compose.onAllNodesWithTag("voicecall-ball-" + mode).fetchSemanticsNodes().isNotEmpty()) return mode
        }
        return null
    }

    private fun awaitBall(mode: String) {
        compose.waitUntil(5_000) { ballMode() == mode }
        assertEquals(mode, ballMode())
    }

    /** 接通:喂一块安静的首块,等到 Active。 */
    private fun reachActive(call: Call) {
        call.audio.offerChunk(amplitude = 100)
        awaitState(call.session) { it is VoiceCallState.Active }
    }

    private fun pcm(sample: Short, bytes: Int): ByteArray {
        val out = ByteArray(bytes)
        for (i in 0 until bytes / 2) {
            out[2 * i] = (sample.toInt() and 0xFF).toByte()
            out[2 * i + 1] = (sample.toInt() shr 8 and 0xFF).toByte()
        }
        return out
    }

    // ---------- 连接 → 听 → 播音动画 → 打断 → 挂断 → 重试 → 上限 ----------

    @Test fun connectingShowsStatusAndWebBallThenActiveShowsClockAndGlobe() {
        val gate = kotlinx.coroutines.CompletableDeferred<CallRealtimeSession>()
        val call = Call(fakeRoute(), connect = { gate.await() })
        show(call)
        // 连接中:状态词 + Web 形态球;计时还没开始
        compose.onNodeWithText("正在连接…").assertIsDisplayed()
        awaitBall("Web")

        // 服务接上了:检查麦克风 → 接通
        gate.complete(call.rt)
        reachActive(call)
        compose.onNodeWithText("在听你说").assertIsDisplayed()
        compose.onNodeWithTag("voicecall-clock", useUnmergedTree = true).assertTextEquals("0:00")
        awaitBall("Globe")
        call.session.end(EndReason.Hangup)
    }

    @Test fun micLevelSwitchesBallToWave() {
        val call = Call(fakeRoute())
        show(call)
        reachActive(call)
        awaitBall("Globe")
        // 用户开口:响亮采集块进来,球换成 Wave
        repeat(3) { call.audio.offerChunk(amplitude = 4_000) }
        awaitBall("Wave")
        call.session.end(EndReason.Hangup)
    }

    @Test fun cloudAudioDrivesSpeakerLevelAndWave() {
        val call = Call(fakeRoute())
        show(call)
        reachActive(call)
        awaitBall("Globe")
        // 助手播音:云端音频进播放队列,电平起来,球换成 Wave
        call.rt.emit(VolcRealtimeEvent.Audio(pcm(4_000, 4_800)))
        awaitBall("Wave")
        call.session.end(EndReason.Hangup)
    }

    @Test fun workingTaskShowsTaskCardAndStatusLines() = workingTaskWithKeyboard(landscape = false)

    @Test fun landscapeKeyboardKeepsInputAndSendVisible() = workingTaskWithKeyboard(landscape = true)

    private fun workingTaskWithKeyboard(landscape: Boolean) {
        val orientation = if (landscape) android.content.pm.ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            else android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        compose.runOnUiThread { compose.activity.requestedOrientation = orientation }
        compose.waitUntil(10_000) {
            compose.activity.resources.configuration.orientation ==
                if (landscape) android.content.res.Configuration.ORIENTATION_LANDSCAPE
                else android.content.res.Configuration.ORIENTATION_PORTRAIT
        }
        val flow = MutableStateFlow<TaskState>(TaskState.Running(1, "正在打开设置"))
        val route = fakeRoute(mapOf("conv-1" to flow))
        val call = Call(route)
        show(call)
        reachActive(call)
        // 打字办事:先点键盘展开输入行,发出去后路由认领,步骤卡上来
        compose.onNodeWithTag("voicecall-keyboard").performClick()
        typeRequest("帮我开深色模式")
        awaitValue { route.taskProgress.value != null }
        if (landscape) {
            // The keyboard and dock can occupy the short viewport; dismiss the real IME to read the feed.
            InstrumentationRegistry.getInstrumentation().sendKeyDownUpSync(android.view.KeyEvent.KEYCODE_BACK)
        }
        awaitText("正在打开设置")
        // 办完:卡片收尾标「已完成」
        flow.value = TaskState.Succeeded("开好了")
        awaitText("已完成")
        compose.onNodeWithTag("voicecall-input").assertTextEquals("")
        call.session.end(EndReason.Hangup)
    }

    @Test fun bargeInInterruptsPlaybackAndCancelsTheRunningTask() {
        val flow = MutableStateFlow<TaskState>(TaskState.Running(1, "正在打开设置"))
        val cancelled = mutableListOf<String>()
        val route = fakeRoute(mapOf("conv-1" to flow), cancelled)
        val call = Call(route)
        show(call)
        reachActive(call)
        compose.onNodeWithTag("voicecall-keyboard").performClick()
        typeRequest("帮我开深色模式")
        awaitText("正在打开设置")
        // 用户开口打断:播放立刻停,已启动未完成的任务取消
        call.rt.emit(VolcRealtimeEvent.UserSpeaking)
        awaitValue { cancelled == listOf("conv-1") }
        assertEquals(1, call.audio.interruptCount)
        awaitText("已取消")
        call.session.end(EndReason.Hangup)
    }

    @Test fun rapidCompletedRequestsKeepSeparateTaskCards() {
        val flow = MutableStateFlow<TaskState>(TaskState.Succeeded("已处理"))
        val route = fakeRoute(mapOf("conv-1" to flow))
        val call = Call(route)
        show(call)
        reachActive(call)
        compose.onNodeWithTag("voicecall-keyboard").performClick()
        listOf("立即完成第一项", "立即完成第二项").forEachIndexed { index, goal ->
            typeRequest(goal)
            compose.waitUntil(5_000) {
                compose.onAllNodesWithTag("voicecall-task").fetchSemanticsNodes().size == index + 1
            }
            awaitValue { !route.busy.value }
        }
        compose.onAllNodesWithTag("voicecall-task").assertCountEquals(2)
        call.session.end(EndReason.Hangup)
    }

    @Test fun hangupShowsEndedCopy() {
        val call = Call(fakeRoute())
        show(call)
        reachActive(call)
        compose.onNodeWithTag("voicecall-hangup").performClick()
        compose.onNodeWithText("通话已结束").assertIsDisplayed()
        assertTrue(call.session.state.value is VoiceCallState.Ended)
        assertEquals(1, call.audio.focusAbandons)
    }

    @Test fun failureShowsErrorCopyAndRetryRerunsTheFlow() {
        val attempts = AtomicInteger(0)
        val call = Call(fakeRoute(), connect = {
            if (attempts.incrementAndGet() == 1) throw VolcRealtimeException(VolcRealtimeException.Kind.TIMEOUT) else rt
        })
        show(call)
        // 第一次失败:错误文案(顶栏状态 + 错误卡各一条) + 就地重试
        awaitText("连接超时，再试一次")
        compose.onNodeWithTag("voicecall-retry").performClick()
        reachActive(call)
        compose.onNodeWithText("在听你说").assertIsDisplayed()
        assertEquals(2, attempts.get())
        call.session.end(EndReason.Hangup)
    }

    @Test fun timeLimitEndsTheCallWithItsOwnCopy() {
        val call = Call(fakeRoute(), timeLimitMs = 300L)
        show(call)
        reachActive(call)
        awaitState(call.session) { it == VoiceCallState.Ended(EndReason.TimeLimit) }
        compose.onNodeWithText("聊满 10 分钟，通话结束").assertIsDisplayed()
    }

    @Test fun collapseInvokesCallback() {
        val collapses = AtomicInteger(0)
        val call = Call(fakeRoute())
        show(call, onCollapse = { collapses.incrementAndGet() })
        reachActive(call)
        compose.onNodeWithTag("voicecall-collapse").performClick()
        assertEquals(1, collapses.get())
        call.session.end(EndReason.Hangup)
    }

    // ---------- 权限 / 凭据的门 ----------

    @Test fun permissionGateRequestsThenPointsToSettings() {
        val requests = AtomicInteger(0)
        val settings = AtomicInteger(0)
        var stage by mutableStateOf(VoiceCallGateStage.NeedPermission)
        compose.setContent {
            PoemAppTheme(reduceMotion = true) {
                VoiceCallGate(
                    stage,
                    onRequestPermission = { requests.incrementAndGet() },
                    onOpenSettings = { settings.incrementAndGet() },
                    onGoConfigure = {},
                    onCollapse = {},
                )
            }
        }
        compose.onNodeWithText("语音通话要用麦克风").assertIsDisplayed()
        compose.onNodeWithText("允许麦克风").performClick()
        assertEquals(1, requests.get())
        // 用户拒绝过:改指到系统设置
        stage = VoiceCallGateStage.PermissionDenied
        compose.onNodeWithText("去设置").performClick()
        assertEquals(1, settings.get())
    }

    @Test fun credentialsGatePointsToSetup() {
        val setups = AtomicInteger(0)
        compose.setContent {
            PoemAppTheme(reduceMotion = true) {
                VoiceCallGate(
                    VoiceCallGateStage.NeedCredentials,
                    onRequestPermission = {},
                    onOpenSettings = {},
                    onGoConfigure = { setups.incrementAndGet() },
                    onCollapse = {},
                )
            }
        }
        compose.onNodeWithText("先配置实时语音").assertIsDisplayed()
        compose.onNodeWithText("去配置").performClick()
        assertEquals(1, setups.get())
    }

    @Test fun unsupportedProtocolGateExplainsAndPointsToSetup() {
        val setups = AtomicInteger(0)
        compose.setContent {
            PoemAppTheme(reduceMotion = true) {
                VoiceCallGate(
                    VoiceCallGateStage.UnsupportedProtocol,
                    onRequestPermission = {},
                    onOpenSettings = {},
                    onGoConfigure = { setups.incrementAndGet() },
                    onCollapse = {},
                )
            }
        }
        compose.onNodeWithText("语音通话需要兼容的配置").assertIsDisplayed()
        compose.onNodeWithText("去配置").performClick()
        assertEquals(1, setups.get())
    }
}
