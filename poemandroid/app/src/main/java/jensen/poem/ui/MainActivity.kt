package jensen.poem.ui

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.Log
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.lifecycleScope
import jensen.poem.BuildConfig
import jensen.poem.PoemApp
import jensen.poem.R
import jensen.poem.about.Diagnostics
import jensen.poem.about.DiagnosticsCollector
import jensen.poem.about.PoemLinks
import jensen.poem.about.QrImage
import jensen.poem.about.ReleaseInfo
import jensen.poem.browser.UserBrowser
import jensen.poem.calls.activeVoiceProfile
import jensen.poem.cap.phone.PhoneServices
import jensen.poem.cap.sandbox.AttachmentFailure
import jensen.poem.cap.phone.setup.DeveloperSettings
import jensen.poem.cap.phone.setup.PairingNotifier
import jensen.poem.cap.web.WebHandover
import jensen.poem.cap.web.WebSites
import jensen.poem.chat.ConversationStore
import jensen.poem.chat.CurrentChat
import jensen.poem.chat.SharedDraft
import jensen.poem.chat.SharedDraftImporter
import jensen.poem.task.ConfirmationNotifier
import jensen.poem.core.learn.knowledge.GuideCatalog
import jensen.poem.core.device.shell.BuiltinShellStatus
import jensen.poem.i18n.AppLanguage
import jensen.poem.memory.MemoryRuntime
import jensen.poem.record.RunStore
import jensen.poem.knowledge.FileRouteStore
import jensen.poem.settings.FeatureFlags
import jensen.poem.settings.Prerequisites
import jensen.poem.settings.ProviderStore
import jensen.poem.settings.SystemStatusMonitor
import jensen.poem.task.TaskService
import jensen.poem.ui.components.KeyboardDismissArea
import jensen.poem.ui.components.glassSource
import jensen.poem.ui.components.rememberGlassBackdrop
import jensen.poem.ui.theme.PoemAppTheme
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.ui.theme.animationsOff
import jensen.poem.ui.theme.appearanceDark
import jensen.poem.ui.theme.systemBarsFor
import jensen.poem.voicecall.ui.VoiceCallDeps
import jensen.poem.voicecall.ui.VoiceCallHost
import jensen.poem.voicecall.VoiceCallService
import jensen.poem.voicecall.VoiceCallTaskLauncher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import jensen.poem.about.ui.AboutCopy
import jensen.poem.about.ui.AboutScreen
import jensen.poem.about.ui.LicensesScreen
import jensen.poem.about.ui.UpdateMirrorsScreen
import jensen.poem.about.ui.UpdateReadyCapsule
import jensen.poem.about.ui.UpdateSheet
import jensen.poem.browser.ui.BrowserScreen
import jensen.poem.browser.ui.WebSitesState
import jensen.poem.calls.ui.CallModeScreen
import jensen.poem.calls.ui.CallSettingsScreen
import jensen.poem.chat.ui.AttachFiles
import jensen.poem.chat.ui.ChatScreen
import jensen.poem.chat.ui.ChatWithDrawer
import jensen.poem.chat.ui.ScreensScreen
import jensen.poem.chat.ui.ShareContent
import jensen.poem.chat.ui.SourceScreen
import jensen.poem.chat.ui.SourceViewModel
import jensen.poem.chat.ui.draft
import jensen.poem.chat.ui.evidenceSource
import jensen.poem.chat.ui.isShareIntent
import jensen.poem.chat.ui.readShare
import jensen.poem.chat.ui.shareCanRead
import jensen.poem.files.ui.FileLibraryScreen
import jensen.poem.memory.ui.MemoryDataScreen
import jensen.poem.memory.ui.MemoryViewModel
import jensen.poem.memory.ui.Segment
import jensen.poem.personal.ui.PersonalAgentScreen
import jensen.poem.settings.ui.Fix
import jensen.poem.settings.ui.LanguagePromptDialog
import jensen.poem.settings.ui.PersonaScreen
import jensen.poem.settings.ui.PhoneSetupScreen
import jensen.poem.settings.ui.SettingsScreen
import jensen.poem.settings.ui.UsageScreen
import jensen.poem.settings.ui.models.ImageModelScreen
import jensen.poem.settings.ui.models.ModelSetupScreen
import jensen.poem.settings.ui.models.ModelsScreen
import jensen.poem.settings.ui.models.refresh
import jensen.poem.setup.ui.Onboarding
import jensen.poem.setup.ui.OnboardingState
import jensen.poem.setup.ui.OnboardingStep
import jensen.poem.setup.ui.WelcomeScreen
import jensen.poem.task.ui.PlansScreen
import jensen.poem.task.ui.RunTimelineScreen
import jensen.poem.task.ui.RunTimelineViewModel
import jensen.poem.task.ui.TaskPlaybackScreen
import jensen.poem.task.ui.TaskReportScreen
import jensen.poem.task.ui.TaskReportViewModel
import jensen.poem.teach.ui.TeachScreen
import jensen.poem.voice.ui.RealtimeVoiceScreen
import jensen.poem.voice.ui.SpeechModelScreen
import jensen.poem.voice.ui.VoiceCatalogScreen
import jensen.poem.voice.ui.VoiceModelScreen
import jensen.poem.voice.ui.VoiceServicesScreen

class MainActivity : ComponentActivity() {
    private lateinit var monitor: SystemStatusMonitor
    private var requestedConversation by mutableStateOf<String?>(null)
    private var requestedCalls by mutableStateOf(false)
    private var requestedCallHistoryId by mutableStateOf<String?>(null)
    private var voiceCallSignal by mutableIntStateOf(0)
    private var openTeach by mutableStateOf(false)
    private var requestedSharedDraft by mutableStateOf<SharedDraftRequest?>(null)
    private var shareJob: Job? = null
    private var shareSerial = 0L
    private var shareInCurrent = false
    private var shareHandled = false
    private var verifiedShareUris: List<String> = emptyList()

    private val notificationPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        // 用户选过「不再询问」时系统不再弹窗,只能去设置里打开
        if (!granted && !shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)) openNotificationSettings()
        monitor.refresh()
    }

    // 安卓 12 及以前套上 App 里选的语言;13 起系统自己套
    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(AppLanguage.wrap(newBase))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) {
            (application as PoemApp).chat.cancelPendingSharedDraft()
        }
        requestedConversation = intent.getStringExtra(EXTRA_OPEN_CONVERSATION)
        requestedCalls = intent.getBooleanExtra(EXTRA_OPEN_CALLS, false)
        requestedCallHistoryId = intent.getStringExtra(EXTRA_CALL_HISTORY_ID)
        takeVoiceCall(intent)
        takeTeach(intent)
        shareInCurrent = savedInstanceState?.getBoolean(STATE_SHARE_IN_CURRENT, false) ?: false
        shareHandled = savedInstanceState?.getBoolean(STATE_SHARE_HANDLED, false) ?: false
        verifiedShareUris = savedInstanceState?.getStringArrayList(STATE_VERIFIED_SHARE_URIS).orEmpty()
        // 已处理完的分享在旋转/重建时不重复触发;真正的冷启动分享或尚未完成的后台分享继续收下。
        if (!shareHandled && (savedInstanceState == null || isShareIntent(intent))) {
            receiveShare(intent, inCurrentConversation = shareInCurrent)
        }
        monitor = SystemStatusMonitor(this, PhoneServices.of(this).shellControl)
        val store = ProviderStore.get(this)
        setContent {
            // 外观按设置来,改了当场换;系统栏图标的深浅跟着界面
            val dark = appearanceDark()
            LaunchedEffect(dark) { systemBarsFor(dark) }
            PoemAppTheme(dark = dark, reduceMotion = animationsOff(this)) {
                // 在输入框外面点一下或拖动就收起键盘,全 App 统一
                KeyboardDismissArea(Modifier.fillMaxSize()) {
                    PoemRoot(
                        store, monitor, ::perform, requestedConversation, { requestedConversation = null },
                        requestedCalls, requestedCallHistoryId, { requestedCalls = false; requestedCallHistoryId = null },
                        voiceCallSignal,
                        requestedSharedDraft,
                        onSharedDraftOpened = { accepted, draft ->
                            requestedSharedDraft = null
                            shareHandled = true
                            // 处理完后换掉 intent,避免后续旋转屏幕再次把这次分享当成新分享或重复弹失败提示。
                            setIntent(Intent(this@MainActivity, MainActivity::class.java))
                            if (!accepted) {
                                (application as PoemApp).sharedDrafts.discard(draft.attachments)
                                Toast.makeText(this@MainActivity, R.string.share_draft_failed, Toast.LENGTH_SHORT).show()
                            }
                        },
                        openTeach = openTeach,
                        onTeachOpened = { openTeach = false },
                    )
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (Build.VERSION.SDK_INT >= 35) {
            setIntent(intent, runCatching { currentCaller }.getOrNull())
        } else {
            setIntent(intent)
        }
        val app = application as PoemApp
        shareJob?.cancel()
        requestedConversation = intent.getStringExtra(EXTRA_OPEN_CONVERSATION)
        requestedCalls = intent.getBooleanExtra(EXTRA_OPEN_CALLS, false)
        requestedCallHistoryId = intent.getStringExtra(EXTRA_CALL_HISTORY_ID)
        if (requestedConversation != null || intent.getBooleanExtra(EXTRA_OPEN_TEACH, false)) {
            app.chat.cancelPendingSharedDraft()
        }
        takeVoiceCall(intent)
        takeTeach(intent)
        requestedSharedDraft?.let { app.sharedDrafts.discard(it.draft.attachments) }
        requestedSharedDraft = null
        // 界面已在后台存活时收到分享:放入当前打开的会话,而不是新建会话。
        shareInCurrent = true
        shareHandled = false
        verifiedShareUris = emptyList()
        receiveShare(intent, inCurrentConversation = true)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean(STATE_SHARE_IN_CURRENT, shareInCurrent)
        outState.putBoolean(STATE_SHARE_HANDLED, shareHandled)
        if (!shareHandled && verifiedShareUris.isNotEmpty()) {
            outState.putStringArrayList(STATE_VERIFIED_SHARE_URIS, ArrayList(verifiedShareUris))
        }
    }

    private fun rejectShare() {
        shareHandled = true
        setIntent(Intent(this, MainActivity::class.java))
        Toast.makeText(this, R.string.share_draft_failed, Toast.LENGTH_SHORT).show()
    }

    private fun receiveShare(intent: Intent, inCurrentConversation: Boolean) {
        val content = readShare(intent) ?: return
        shareJob?.cancel()
        when (content) {
            ShareContent.Rejected -> rejectShare()
            is ShareContent.Text -> requestedSharedDraft = SharedDraftRequest(SharedDraft("", content.text), ++shareSerial, inCurrentConversation)
            is ShareContent.Files -> {
                val uriStrings = content.uris.map { it.toString() }
                if (verifiedShareUris != uriStrings && content.uris.any { !shareCanRead(intent, it, content.clipUris) }) {
                    return rejectShare()
                }
                verifiedShareUris = uriStrings
                shareJob = lifecycleScope.launch {
                    val prepared = SharedDraftImporter(this@MainActivity, (application as PoemApp).sharedDrafts)
                        .attachments(content.text, content.uris, content.type)
                    if (prepared == null) rejectShare()
                    else requestedSharedDraft = SharedDraftRequest(
                        prepared.draft, ++shareSerial, inCurrentConversation,
                        rejected = prepared.failures, overLimit = content.overLimit,
                    )
                }
            }
        }
    }

    private var updateWatch: Job? = null

    override fun onStart() {
        super.onStart()
        // 用户先前点了「完全退出」:打开 Poem 就回来,胶囊和退出时略过的启动工作在这里补上
        jensen.poem.PoemQuit.resume(this)
        monitor.start()
        // 每次打开都悄悄查一次新版本(两分钟内连着打开的只查一次),失败不吭声
        val app = application as PoemApp
        val check = app.updates.autoCheckInBackground()
        updateWatch = lifecycleScope.launch {
            check.join()
            app.automaticUpdates.watch(app.updates.state)
        }
        // 电脑连接开着、服务却不在(被系统停过、从后台没能起来):界面在前台时补起来
        (application as PoemApp).mcp.ensureRunning()
    }

    override fun onResume() {
        super.onResume()
        foreground = true
        monitor.refresh()
        // 回到前台时按最新设置查一次自动归档(启动时也查过,这里照顾长期不退出的进程)
        (application as PoemApp).autoArchiveNow()
    }

    override fun onStop() {
        updateWatch?.cancel()
        monitor.stop()
        foreground = false
        super.onStop()
    }

    override fun onDestroy() {
        shareJob?.cancel()
        // 还没绑到对话的私有副本随这次接收结束清掉;已接受的草稿由 CurrentChat 恢复,不在这里删除。
        requestedSharedDraft?.let { (application as PoemApp).sharedDrafts.discard(it.draft.attachments) }
        requestedSharedDraft = null
        if (isFinishing) {
            (application as PoemApp).chat.cancelPendingSharedDraft()
        }
        super.onDestroy()
    }

    private val phone get() = PhoneServices.of(this)

    private fun perform(fix: Fix) {
        when (fix) {
            Fix.OpenAccessibility -> open(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
            Fix.OpenAppInfo -> open(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
            Fix.AllowNotifications -> {
                val needsGrant = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                    checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                if (needsGrant) notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS) else openNotificationSettings()
            }
            Fix.OpenAttentionChannel -> openChannelSettings(TaskService.CHANNEL_ATTENTION)
            Fix.OpenResultChannel -> openChannelSettings(TaskService.CHANNEL_RESULT)
            Fix.OpenProgressChannel -> openChannelSettings(TaskService.CHANNEL_PROGRESS)
            Fix.OpenLiveTaskSettings -> if (Build.VERSION.SDK_INT >= 36) {
                try {
                    startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_PROMOTION_SETTINGS)
                        .putExtra(Settings.EXTRA_APP_PACKAGE, packageName))
                } catch (_: ActivityNotFoundException) {
                    openNotificationSettings()
                }
            } else openNotificationSettings()
            Fix.OpenPairingChannel -> openChannelSettings(PairingNotifier.ensureChannel(this).id)
            Fix.AddModel -> Unit // 设置页自己处理
            // 换页由 PoemRoot 处理
            Fix.OpenPhoneSetup, Fix.OpenPhoneOps, Fix.RepairPhoneHelper -> Unit
            Fix.RetryPhoneHelper -> phone.pairing.scope.launch {
                phone.sharedShell.reconnect()
                phone.shellControl.retry()
            }
            Fix.UnpairPhoneHelper -> phone.pairing.scope.launch { phone.recovery.unpair() }
            Fix.OpenAboutPhone -> openFirst(DeveloperSettings.aboutPhone())
            Fix.OpenDeveloperOptions -> openFirst(DeveloperSettings.developerOptionsPage())
            Fix.OpenUsbDebugging -> openFirst(DeveloperSettings.usbDebuggingPage())
            Fix.OpenWirelessDebugging -> openFirst(DeveloperSettings.wirelessDebuggingPage())
            Fix.OpenWifi -> openFirst(DeveloperSettings.wifiPage())
        }
    }

    private fun appNotificationSettings() =
        Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName)

    private fun openNotificationSettings() = open(appNotificationSettings())

    /** 直接打开某个通知频道的设置页;系统没有这个页面时退回应用通知总页。 */
    private fun openChannelSettings(channelId: String) {
        val channelPage = Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
            .putExtra(Settings.EXTRA_APP_PACKAGE, packageName).putExtra(Settings.EXTRA_CHANNEL_ID, channelId)
        firstThatStarts(listOf(channelPage, appNotificationSettings())) { intent ->
            if (intent.resolveActivity(packageManager) == null) false
            else try { startActivity(intent); true } catch (e: ActivityNotFoundException) { false }
        }
    }

    /** 依次试,第一个能打开的就用:各家设置页不一定都认同一个入口。 */
    private fun openFirst(intents: List<Intent>) {
        val hit = intents.firstOrNull { it.resolveActivity(packageManager) != null } ?: intents.last()
        open(hit)
    }

    private fun open(intent: Intent) {
        try {
            startActivity(intent)
        } catch (e: ActivityNotFoundException) {
            Log.w(TAG, "no activity for ${intent.action}", e)
        }
    }

    private fun takeTeach(intent: Intent) {
        if (!intent.getBooleanExtra(EXTRA_OPEN_TEACH, false)) return
        openTeach = true
        (application as PoemApp).teach.prefill(intent.getStringExtra(EXTRA_TEACH_GOAL))
        intent.removeExtra(EXTRA_OPEN_TEACH)
    }

    /** 胶囊菜单「语音聊天」直开:信号 +1 交给界面层;读一次就摘掉,旋转不重复触发。 */
    private fun takeVoiceCall(intent: Intent) {
        if (!intent.getBooleanExtra(EXTRA_OPEN_VOICE_CALL, false)) return
        voiceCallSignal++
        intent.removeExtra(EXTRA_OPEN_VOICE_CALL)
    }

    companion object {
        const val EXTRA_OPEN_CONVERSATION = "open_conversation"
        const val EXTRA_OPEN_CALLS = "open_calls"
        const val EXTRA_CALL_HISTORY_ID = "call_history_id"
        const val EXTRA_OPEN_TEACH = "open_teach"
        const val EXTRA_TEACH_GOAL = "teach_goal"
        const val EXTRA_OPEN_VOICE_CALL = "open_voice_call"
        private const val STATE_SHARE_IN_CURRENT = "share_in_current"
        private const val STATE_SHARE_HANDLED = "share_handled"
        private const val STATE_VERIFIED_SHARE_URIS = "verified_share_uris"
        private const val TAG = "PoemMain"

        /** 主界面(聊天)此刻是否在前台可见。任务完成时据此决定要不要弹完成通知(#731)。 */
        @Volatile var foreground: Boolean = false
    }
}

/** 用系统浏览器打开外部链接(GitHub、X 等);没有浏览器时提示一句。 */
internal fun openInBrowser(context: Context, url: String) {
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE))
    } catch (e: ActivityNotFoundException) {
        Toast.makeText(context, AboutCopy.NO_BROWSER, Toast.LENGTH_SHORT).show()
    }
}

/** 依次试 [candidates],第一个 [start] 成功的就停;都不行返回 false。系统设置页各家不一定都有,靠这个退回通用页。 */
internal fun <T> firstThatStarts(candidates: List<T>, start: (T) -> Boolean): Boolean = candidates.any(start)

private data class SharedDraftRequest(
    val draft: SharedDraft,
    val serial: Long,
    val inCurrentConversation: Boolean = false,
    val rejected: List<AttachmentFailure> = emptyList(),
    val overLimit: Int = 0,
)

/**
 * 页面切换:对话页是根,侧栏和设置等入口把页面压进 [NavStack],返回键和页面上的返回按钮都走 [NavStack.back]。
 * 各页面只通过回调进出,不知道彼此。
 */
@Composable
private fun PoemRoot(
    store: ProviderStore,
    monitor: SystemStatusMonitor,
    activityFix: (Fix) -> Unit,
    requestedConversation: String?,
    onConversationOpened: () -> Unit,
    requestedCalls: Boolean,
    requestedCallHistoryId: String?,
    onCallsOpened: () -> Unit,
    voiceCallSignal: Int,
    sharedDraft: SharedDraftRequest?,
    onSharedDraftOpened: (Boolean, SharedDraft) -> Unit,
    openTeach: Boolean,
    onTeachOpened: () -> Unit,
) {
    val context = LocalContext.current
    var focusedCallHistoryId by remember { mutableStateOf<String?>(null) }
    val personalStart = remember { FeatureFlags.get(context).personalStart() }
    // 手机 / 电脑:选的哪一侧(记在本机)、打开着的电脑会话
    val computers = (context.applicationContext as PoemApp).computers
    val side by computers.side.collectAsState()
    val accountList by computers.list.collectAsState()
    var openComputerChat by rememberSaveable { mutableStateOf<String?>(null) }
    // 切到电脑一侧时开始读它的会话列表(切回手机就停)
    LaunchedEffect(side) { if (side == jensen.poem.computer.Side.Computer) computers.refresh() }
    val nav = rememberNavStack(if (personalStart && requestedConversation == null) Route.Personal else Route.Chat)
    val accountSignedIn = remember(accountList, nav.current) { computers.hasRelay }
    var filesFromDrawer by rememberSaveable { mutableStateOf(false) }
    var filesConversation by rememberSaveable { mutableStateOf<String?>(null) }
    // 从设置页「重新配对」进来时先回到配对一步
    var setupRepair by rememberSaveable { mutableStateOf(false) }
    // 首次上手正在走哪一步;为空时不在上手流程里。配置模型页从哪儿来就回哪儿去
    var onboarding by rememberSaveable { mutableStateOf<OnboardingStep?>(null) }
    var openPhoneOps by rememberSaveable { mutableStateOf(false) }
    val onFix: (Fix) -> Unit = { fix ->
        when (fix) {
            Fix.AddModel -> nav.push(Route.Models)
            Fix.OpenPhoneSetup, Fix.RepairPhoneHelper -> {
                setupRepair = fix == Fix.RepairPhoneHelper
                nav.push(Route.PhoneSetup)
            }
            Fix.OpenPhoneOps -> {
                openPhoneOps = true
                nav.push(Route.Settings)
            }
            else -> activityFix(fix)
        }
    }
    var runId by rememberSaveable { mutableStateOf<String?>(null) }
    var reportRunId by rememberSaveable { mutableStateOf<String?>(null) }
    var playbackScreenshotId by rememberSaveable { mutableStateOf<Int?>(null) }
    var sourceRunId by rememberSaveable { mutableStateOf<String?>(null) }
    var sourceLegacyText by rememberSaveable { mutableStateOf<String?>(null) }
    val status by monitor.status.collectAsState()
    val roles by store.roles.collectAsState()
    val hasMain = roles.hasMain
    val check = Prerequisites.check(status, hasMain)
    val app = context.applicationContext as PoemApp
    val personasOn = FeatureFlags.get(context).persona()
    // 通话入口:输入栏常驻听筒按钮;信号一涨就亮出通话页(直开 extra 或按钮都行)
    var localVoiceCall by remember { mutableIntStateOf(0) }
    val voiceCallScope = rememberCoroutineScope()
    val voiceCallResumed = remember { MutableStateFlow(true) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { voiceCallResumed.value = true }
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) { voiceCallResumed.value = false }
    val voiceCallDeps = remember(app) {
        VoiceCallDeps(
            context = context,
            scope = voiceCallScope,
            appScope = app.appScope,
            profile = { app.calls.activeVoiceProfile() },
            credentials = { app.calls.voiceProfiles.credentials(it) },
            foregroundResumed = voiceCallResumed,
            launcher = VoiceCallTaskLauncher { goal ->
                ConversationStore.shared(context).newConversation().also { id ->
                    TaskService.start(context, goal, id)
                }
            },
            runState = { app.taskState.run(it)?.state },
            cancelTask = { id -> app.taskState.run(id)?.key?.let { TaskService.cancel(context, it) } },
            conversationId = { app.chat.ui.value.conversationId },
            appendTurn = { id, turn -> ConversationStore.shared(context).append(id, turn) },
            attachService = { VoiceCallService.attach(context, it) },
        )
    }
    // 查到的新版本:侧栏、设置首页、关于页的红点都看它
    val updateState by app.updates.state.collectAsState()
    val autoUpdate by app.automaticUpdates.enabled.collectAsState()
    val readyUpdate by app.automaticUpdates.ready.collectAsState()
    val mirrorEnabled by app.updateMirrors.enabled.collectAsState()
    val mirrors by app.updateMirrors.mirrors.collectAsState()
    val mirrorScope = rememberCoroutineScope()
    LaunchedEffect(requestedConversation) {
        if (requestedConversation != null) {
            if (requestedConversation == "personal-main") nav.show(Route.Personal)
            else {
                computers.select(jensen.poem.computer.Side.Phone)
                app.chat.openConversation(requestedConversation)
                nav.reset()
            }
            onConversationOpened()
        }
    }
    LaunchedEffect(requestedCalls, requestedCallHistoryId) {
        if (requestedCalls) {
            focusedCallHistoryId = requestedCallHistoryId
            nav.push(Route.Calls)
            onCallsOpened()
        }
    }
    LaunchedEffect(sharedDraft) {
        val draft = sharedDraft?.draft
        if (draft != null) {
            val accepted = app.chat.openSharedDraft(
                draft,
                inCurrentConversation = sharedDraft.inCurrentConversation,
                rejected = sharedDraft.rejected,
                overLimit = sharedDraft.overLimit,
            )
            if (accepted) { computers.select(jensen.poem.computer.Side.Phone); nav.reset() }
            onSharedDraftOpened(accepted, draft)
        }
    }
    // 消费任务或内部通知入口提交的自身操作请求。
    suspend fun openSelfFile(file: jensen.poem.self.SelfFileRequest) {
        if (!AttachFiles.openSent(context, file.conversationId, file.path)) {
            Toast.makeText(context, R.string.self_file_failed, Toast.LENGTH_SHORT).show()
        }
    }
    fun openSelfUrl(url: String, newTab: Boolean = false, show: Boolean = true) {
        nav.push(Route.Browser)
        val browser = UserBrowser.of(context)
        val error = if (newTab) browser.openInNewTab(url, select = show) else browser.open(url)
        error?.let { Toast.makeText(context, R.string.self_browser_failed, Toast.LENGTH_SHORT).show() }
    }
    fun openSelfLogin(host: String) {
        nav.push(Route.Browser)
        UserBrowser.of(context).openFavorite(jensen.poem.browser.FavoriteSite(host, loggedIn = false))
            ?.let { Toast.makeText(context, R.string.self_browser_failed, Toast.LENGTH_SHORT).show() }
    }
    val selfRequest by app.selfUi.request.collectAsState()
    LaunchedEffect(selfRequest?.id) {
        val r = selfRequest ?: return@LaunchedEffect
        when {
            r.url != null -> openSelfUrl(r.url, r.newTab, r.show)
            r.loginHost != null -> openSelfLogin(r.loginHost)
            r.file != null -> openSelfFile(r.file)
            r.screen != null -> nav.push(r.screen.route())
        }
        app.selfUi.consumed(r.id)
    }
    val release = remember { Build.VERSION.RELEASE }
    // 结果卡片上点了「看看」:打开技能分段
    val memoryRuntime = remember { MemoryRuntime.of(context) }
    val phoneSetup = remember { PhoneServices.of(context).setupPrompt }
    val openMemory by memoryRuntime.openRequest.collectAsState()
    LaunchedEffect(openMemory) { if (openMemory != null) nav.push(Route.Memory) }
    LaunchedEffect(openTeach) {
        if (openTeach) {
            nav.push(Route.Teach)
            onTeachOpened()
        }
    }
    // 第一次打开:欢迎 → 配置模型 → 手机操作;配过模型的跳过前两步,手机操作已就绪或看过引导的跳过最后一步
    val onboardingState = remember { OnboardingState(context) }
    fun onboardingInputs() = Onboarding.Inputs(
        hasMainModel = store.roles.value.hasMain,
        modelSetupDone = onboardingState.modelSetupDone(),
        phoneNeeded = status.builtinShell != BuiltinShellStatus.Running && status.sdkInt >= Prerequisites.MIN_SDK,
        phoneGuideSeen = phoneSetup.guideSeen(),
    )
    fun goOnboarding(step: OnboardingStep?) {
        onboarding = step
        when (step) {
            // 上手的每一步都直接放在对话页上面一层,做完回到对话页
            OnboardingStep.Welcome -> nav.show(Route.Welcome)
            OnboardingStep.Model -> nav.show(Route.ModelSetup)
            OnboardingStep.Phone -> { setupRepair = false; nav.show(Route.PhoneSetup) }
            null -> nav.reset()
        }
    }
    LaunchedEffect(Unit) {
        if (onboarding == null && requestedConversation == null && sharedDraft == null && nav.current != Route.Personal) {
            Onboarding.start(onboardingInputs())?.let(::goOnboarding)
        }
    }
    val phoneSetupNeed by phoneSetup.needed.collectAsState()
    // 页面有自己的返回处理时(设置页里的子页、侧栏)由它们先接;这里只管退回上一页
    BackHandler(enabled = nav.canGoBack) { nav.back() }
    val back: () -> Unit = { nav.back() }
    // 聊天页离开组合树时保留列表位置和输入内容，返回设置页等子页面后原样恢复。
    val screenStates = rememberSaveableStateHolder()
    val sidebarPage = nav.current in setOf(Route.Chat, Route.Personal, Route.Plans, Route.Memory, Route.Browser)
    jensen.poem.ui.components.BackNavigationArea(enabled = nav.canGoBack) {
    AdaptiveWindow(navigation = sidebarPage) {
        val page: @Composable (() -> Unit) -> Unit = { openDrawer ->
    // 全局换页套滑动推入过渡;页内一律用 route 不用 nav.current:过渡动画期间旧页还在渲染,读实时状态会瞬间变脸
    NavSlide(nav.stack, depth = { it.size }) { stack ->
    val route = stack.last()
    when (route) {
        Route.PhoneSetup -> PhoneSetupScreen(status, setupRepair, onFix, onboarding = onboarding == OnboardingStep.Phone) {
            phoneSetup.markGuideSeen()
            if (onboarding == OnboardingStep.Phone) goOnboarding(null) else nav.back()
        }
        Route.Welcome -> WelcomeScreen { goOnboarding(OnboardingStep.Model) }
        Route.ModelSetup -> {
            val inOnboarding = onboarding == OnboardingStep.Model
            ModelSetupScreen(
                store, onboarding = inOnboarding,
                onBack = { if (inOnboarding) goOnboarding(OnboardingStep.Welcome) else nav.back() },
                onDone = {
                    if (inOnboarding) {
                        onboardingState.markModelSetupDone()
                        goOnboarding(Onboarding.next(OnboardingStep.Model, onboardingInputs()))
                    } else nav.back()
                },
            )
        }
        Route.Chat, Route.Personal -> screenStates.SaveableStateProvider(route.name) {
            // 对话页重新看得见(回到前台、从别的页面回来):补上别处存进来的轮次,接上别处开始的任务
            LifecycleStartEffect(Unit) {
                app.chat.refresh()
                onStopOrDispose {}
            }
            Box(Modifier.fillMaxSize()) {
                    val readyRelease = readyUpdate?.takeIf { autoUpdate && it.apkUrl == updateState.update?.apkUrl }
                    val updateBackdrop = if (readyRelease != null) rememberGlassBackdrop() else null
                    Box(Modifier.fillMaxSize().glassSource(updateBackdrop)) {
                        val chatId = openComputerChat
                        if (side == jensen.poem.computer.Side.Computer) {
                            // 选了"电脑":正文换成电脑会话;还没打开任何会话时是一段说明
                            if (chatId != null && (computers.hasRelay || computers.openComputer != null)) {
                                val session = remember(chatId, computers.openComputer?.id, computers.hasRelay) { computers.session(chatId) }
                                val mode by session.mode.collectAsState()
                                val desktopChat = computers.hasRelay
                                jensen.poem.ui.ComputerChatScreen(
                                    session, mode, openDrawer,
                                    onFork = if (desktopChat) ({ mid ->
                                        val branchId = computers.forkComputerChat(chatId, mid)
                                        if (openComputerChat == chatId) openComputerChat = branchId
                                    }) else null,
                                    onRollback = if (desktopChat) ({ mid -> computers.rollbackComputerChat(chatId, mid) }) else null,
                                    onManageModels = if (desktopChat) ({ nav.push(Route.ComputerModels) }) else null,
                                    chatId = chatId,
                                )
                            } else {
                                jensen.poem.ui.ComputerHomeHint(onOpenDrawer = openDrawer)
                            }
                        } else if (route == Route.Personal) PersonalAgentScreen(
                            runtime = app.personal,
                            voice = app.voice,
                            onOpenDrawer = openDrawer,
                            onOpenTask = { id -> app.chat.openPersonalTask(id); nav.reset() },
                            memoryRuntime = memoryRuntime,
                            onModels = { nav.push(Route.Models) },
                            onPickSpeech = { nav.push(Route.SpeechModel) },
                            onOpenAccount = { nav.push(Route.Account) }, accountSignedIn = accountSignedIn,
                        ) else ChatScreen(
                            vm = app.chat,
                            check = check,
                            frames = app.taskState.frames,
                            webOpen = app.tasks.webScreenOpen,
                            pipInput = app.taskState.pipInput,
                            pipSoundOn = app.taskState.pipSoundOn,
                            pipOperateEnabled = FeatureFlags.get(context).pipOperate(),
                            reduceMotion = PoemTheme.reduceMotion,
                            onOpenDrawer = openDrawer,
                            openSettings = { nav.push(Route.Settings) },
                            onOpenBrowser = { nav.push(Route.Browser) },
                            openRun = { runId = it; nav.push(Route.Run) },
                            openReport = { reportRunId = it; nav.push(Route.Report) },
                            openPlayback = { reportRunId = it; playbackScreenshotId = null; nav.push(Route.Playback) },
                            phoneSetupNeed = (if (status.builtinShell != BuiltinShellStatus.Running) phoneSetupNeed else null),
                            openPhoneSetup = { onFix(Fix.OpenPhoneSetup) },
                            loadSource = { id ->
                                withContext(Dispatchers.IO) { evidenceSource(RunStore(context).events(id)) { ConfirmationNotifier.appLabel(context, it) } }
                            },
                            openSource = { id, legacy ->
                                sourceRunId = id
                                sourceLegacyText = legacy
                                nav.push(Route.Source)
                            },
                            voice = app.voice,
                            openSpeechModel = { nav.push(Route.SpeechModel) },
                            onOpenTeach = { hint ->
                                app.teach.prefill(hint)
                                nav.push(Route.Teach)
                            },
                            // 入口常驻:没配凭据/协议不兼容时进的是门禁页(说明 + 去配置),不静默消失
                            onVoiceCall = { localVoiceCall++ },
                            onManageModels = { nav.push(Route.Models) },
                            onOpenAccount = { nav.push(Route.Account) },
                            accountSignedIn = accountSignedIn,
                        )
                    }
                    var installUpdate by remember { mutableStateOf<ReleaseInfo?>(null) }
                    readyRelease?.let { release ->
                        UpdateReadyCapsule(
                            release,
                            onInstall = {
                                installUpdate = release
                                app.automaticUpdates.dismiss(release)
                            },
                            onTimeout = { app.automaticUpdates.dismiss(release) },
                            onDisable = { app.automaticUpdates.setEnabled(false) },
                            backdrop = updateBackdrop,
                            modifier = Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = 54.dp),
                        )
                    }
                    installUpdate?.let { release ->
                        UpdateSheet(release, BuildConfig.VERSION_NAME, BuildConfig.BETA,
                            onOpenUrl = { openInBrowser(context, it) }, onDismiss = { installUpdate = null })
                    }
                }
        }
        Route.Settings -> {
            val autonomous by app.approvals.autonomous.collectAsState()
            SettingsScreen(store, status, release, onFix, onBack = back, onOpenMemory = { nav.push(Route.Memory) },
                onOpenModels = { nav.push(Route.Models) },
                onOpenBrowser = { nav.push(Route.Browser) },
                onOpenFiles = { filesFromDrawer = false; filesConversation = app.chat.ui.value.conversationId; nav.push(Route.Files) },
                onOpenPersonal = { nav.show(Route.Personal) },
                onOpenPlans = { nav.push(Route.Plans) },
                onOpenPersonas = if (personasOn) ({ nav.push(Route.Persona) }) else null,
                autonomous = autonomous, onAutonomous = app.approvalControl::setAutonomous,
                updateVersion = updateState.update?.version, onOpenAbout = { nav.push(Route.About) },
                onOpenVoiceCatalog = { nav.push(Route.VoiceServices) },
                mcpServers = app.mcpServers,
                openPhoneOps = openPhoneOps, onPhoneOpsOpened = { openPhoneOps = false },
                onOpenComputerSettings = { nav.push(Route.ComputerSettings) },
                onOpenAccount = { nav.push(Route.Account) },
                accountSignedIn = accountSignedIn,
                currentComputerChatId = openComputerChat)
        }
        Route.Models -> ModelsScreen(store, onBack = back, onOpenSpeech = { nav.push(Route.SpeechModel) }, onOpenVoice = { nav.push(Route.VoiceModel) }, onOpenImage = { nav.push(Route.ImageModel) }, onOpenUsage = { nav.push(Route.Usage) }, onOpenVoiceCatalog = { nav.push(Route.VoiceServices) }, onOpenCallMode = { nav.push(Route.CallMode) },
            computers = computers, onOpenComputerModels = { nav.push(Route.ComputerModels) }, onOpenComputerSettings = { nav.push(Route.ComputerSettings) })
        Route.ComputerPair -> jensen.poem.ui.ComputerPairScreen(
            computers, onBack = back,
            // 配好了:回到对话页,并切到电脑一侧看它的会话
            onDone = { computers.select(jensen.poem.computer.Side.Computer); nav.reset() },
        )
        Route.Account -> {
            var signedIn by remember { mutableStateOf(computers.hasRelay) }
            if (signedIn) {
                AccountScreen(computers, onBack = back,
                    onSignedOut = { signedIn = false }, onNeedLogin = { signedIn = false })
            } else {
                jensen.poem.ui.ComputerPairScreen(computers, onBack = back, onDone = { signedIn = true })
            }
        }
        Route.ComputerSettings -> jensen.poem.ui.ComputerSettingsScreen(computers, onBack = back)
        Route.ComputerModels -> jensen.poem.ui.ComputerModelsScreen(computers, onBack = back)
        Route.VoiceModel -> VoiceModelScreen(store, onBack = back, onOpenServices = { nav.push(Route.VoiceServices) })
        Route.CallMode -> CallModeScreen(onBack = back, onOpenStt = { nav.push(Route.SpeechModel) }, onOpenTts = { nav.push(Route.VoiceModel) }, onOpenRealtime = { nav.push(Route.RealtimeVoice) })
        Route.RealtimeVoice -> RealtimeVoiceScreen(store, onBack = back, onOpenCalls = { nav.push(Route.Calls) }, onOpenServices = { nav.push(Route.VoiceServices) })
        Route.VoiceServices -> VoiceServicesScreen(store, onBack = back, onOpenCustom = { nav.push(Route.VoiceCatalog) })
        Route.VoiceCatalog -> VoiceCatalogScreen(jensen.poem.voice.model.VoiceModelEnvironment.get(context), onBack = back)
        Route.ImageModel -> ImageModelScreen(store, onBack = back)
        Route.Persona -> if (personasOn) PersonaScreen(app.personas, onBack = back) else LaunchedEffect(Unit) { nav.back() }
        Route.Usage -> UsageScreen(app.usage, store, onBack = back)
        Route.SpeechModel -> SpeechModelScreen(store, onBack = back, onOpenServices = { nav.push(Route.VoiceServices) })
        Route.About -> AboutScreen(
            versionName = BuildConfig.VERSION_NAME, build = BuildConfig.GIT_HASH, beta = BuildConfig.BETA,
            update = updateState,
            issueUrl = remember {
                PoemLinks.issueUrl(
                    PoemLinks.Device(
                        Build.MANUFACTURER, Build.MODEL, Build.VERSION.RELEASE, Build.VERSION.SDK_INT,
                        BuildConfig.VERSION_NAME, BuildConfig.GIT_HASH,
                    ),
                )
            },
            onCheck = app.updates::checkInBackground,
            autoUpdate = autoUpdate,
            onAutoUpdate = app.automaticUpdates::setEnabled,
            mirrorEnabled = mirrorEnabled,
            mirrorCount = mirrors.size,
            onMirrorEnabled = { on ->
                mirrorScope.launch {
                    val error = withContext(Dispatchers.IO) { app.updateMirrors.setEnabled(on) }
                    if (error != null) Toast.makeText(context, R.string.about_mirrors_save_failed, Toast.LENGTH_SHORT).show()
                }
            },
            onOpenMirrors = { nav.push(Route.UpdateMirrors) },
            onOpenUrl = { openInBrowser(context, it) },
            onSaveQr = { QrImage.saveToPictures(context) },
            onOpenLicense = { nav.push(Route.License) },
            onBack = back,
            diagnostics = {
                Diagnostics.render(DiagnosticsCollector.collect(context, status))
            },
        )
        Route.UpdateMirrors -> UpdateMirrorsScreen(app.updateMirrors, onBack = back)
        Route.License -> LicensesScreen(onBack = back)
        Route.Browser -> BrowserScreen(remember { UserBrowser.of(context) }, onBack = back)
        Route.Files -> FileLibraryScreen(app.chat, filesConversation, filesFromDrawer, onBack = back, onAdded = { id ->
            app.chat.openConversation(id)
            val opened = app.chat.ui.value.conversationId == id
            if (opened) nav.reset()
            opened
        }, onOpenSource = { id, target ->
            app.chat.openConversationAt(id, target)
            val opened = app.chat.ui.value.conversationId == id
            if (opened) nav.reset()
            opened
        })
        Route.Memory -> {
            val registry = remember { WebSites.registry(context) }
            val sites by registry.entries.collectAsState()
            val webSites = WebSitesState(
                sites = sites,
                onOpenLogin = { WebHandover.showLogin(context, it) },
                onLogout = { WebSites.login(context).logout(it) },
                onLogoutAll = { WebSites.logoutAll(context) },
            )
            val routeStore = remember { FileRouteStore.shared(context) }
            var routeCount by remember { mutableStateOf<Int?>(null) }
            // 第一次取记忆要读盘解密,放到后台线程;页面的协程跟着这一屏走
            val vmScope = rememberCoroutineScope()
            LaunchedEffect(Unit) { routeCount = withContext(Dispatchers.IO) { runCatching { routeStore.count() }.getOrNull() } }
            val vm by produceState<MemoryViewModel?>(null) {
                value = withContext(Dispatchers.IO) {
                    val bundled = GuideCatalog.loadBundled()
                    MemoryViewModel(
                        memoryRuntime.store(), memoryRuntime.settings(), memoryRuntime.skills(),
                        vmScope, memoryRuntime.file().brokenNotice,
                        wipe = { memoryRuntime.scope.launch(Dispatchers.IO) { memoryRuntime.wipeAll() } },
                        onForgotten = { id -> memoryRuntime.scope.launch(Dispatchers.IO) { memoryRuntime.stripMemory(setOf(id)) } },
                        runnableScripts = bundled.runnableScripts(),
                        appDrafts = memoryRuntime.appKnowledge(),
                        builtinSkillNames = bundled.items.map { it.name }.toSet(),
                        onSkillRetired = { app.teach.forget(it) },
                    )
                }
            }
            vm?.let { m ->
                // 从结果卡片的「看看」进来:直接看技能分段
                LaunchedEffect(m) {
                    val open = memoryRuntime.openRequest.value
                    if (open != null) m.select(if (open.draftId != null) Segment.Pending else Segment.Skills)
                }
                MemoryDataScreen(
                    m, webSites, routeCount,
                    onClearRoutes = {
                        vmScope.launch { routeCount = withContext(Dispatchers.IO) { routeStore.clear(); routeStore.count() } }
                    },
                    onBack = { memoryRuntime.requestOpen(null); nav.back() },
                )
            }
        }
        Route.Run -> {
            val id = runId
            val vm = remember(id) { id?.let { RunTimelineViewModel(
                    RunStore(context), it, resolveMemory = app.chat::usedMemoryTexts,
                    alive = { run -> app.taskState.runs.value.any { r -> r.runId.value == run } },
                ) } }
            if (vm != null) RunTimelineScreen(vm, back) else LaunchedEffect(Unit) { nav.back() }
        }
        Route.Report, Route.Playback -> {
            val id = reportRunId
            val vm = remember(id) { id?.let { TaskReportViewModel(RunStore(context), it) } }
            if (vm == null) LaunchedEffect(Unit) { nav.back() }
            else if (route == Route.Report) TaskReportScreen(vm, back,
                onReplay = { playbackScreenshotId = it; nav.push(Route.Playback) },
                onTimeline = { runId = id; nav.push(Route.Run) })
            else TaskPlaybackScreen(vm, playbackScreenshotId, back)
        }
        Route.Source -> {
            val vm = remember(sourceRunId, sourceLegacyText) {
                SourceViewModel(RunStore(context), sourceRunId, sourceLegacyText) { ConfirmationNotifier.appLabel(context, it) }
            }
            SourceScreen(vm, back)
        }
        Route.Plans -> PlansScreen(context, onBack = back, onOpenConversation = {
            app.chat.openConversation(it)
            nav.reset()
        })
        Route.Teach -> TeachScreen(
            app.teach,
            onBack = { nav.back() },
        )
        Route.Screens -> ScreensScreen(app.taskState, onBack = back, onOpenConversation = {
            app.chat.openConversation(it)
            nav.reset()
        })
        Route.Calls -> CallSettingsScreen(app.calls, onBack = back, standalone = true, initialHistoryCallId = focusedCallHistoryId, onOpenVoiceCatalog = { nav.push(Route.VoiceServices) })
    }
    }
        }
        val permanent = LocalAdaptiveLayout.current.hasNavigation
        if (nav.current == Route.Chat || nav.current == Route.Personal || (permanent && sidebarPage)) {
            fun openFromSidebar(route: Route) {
                if (permanent && nav.current != Route.Chat && nav.current != Route.Personal) nav.reset()
                nav.pushFromDrawer(route)
            }
            ChatWithDrawer(
                vm = app.chat,
                check = check,
                reduceMotion = PoemTheme.reduceMotion,
                conversations = { ConversationStore.shared(context).list(includeArchived = true) },
                conversationChanges = ConversationStore.shared(context).changes,
                conversationTitle = { ConversationStore.shared(context).title(it) },
                search = ConversationStore.shared(context).search,
                onSettings = { openFromSidebar(Route.Settings) },
                onScreens = { openFromSidebar(Route.Screens) },
                onAbout = { openFromSidebar(Route.About) },
                updateAvailable = AboutCopy.drawerDot(updateState),
                reopen = nav.reopenDrawer,
                onReopened = nav::drawerReopened,
                onRegularChat = nav::reset,
                resetKey = nav.resetSerial,
                onPersonal = { computers.select(jensen.poem.computer.Side.Phone); nav.show(Route.Personal) },
                onFiles = { filesFromDrawer = true; filesConversation = app.chat.ui.value.conversationId; nav.pushFromDrawer(Route.Files) },
                onAccount = { nav.pushFromDrawer(Route.Account) },
                accountSignedIn = accountSignedIn,
                computer = jensen.poem.ui.ComputerDrawer(
                    hub = computers,
                    side = side,
                    onSide = computers::select,
                    onPair = { nav.pushFromDrawer(Route.ComputerPair) },
                    onOpen = { item -> openComputerChat = item.agentId },
                    openAgentId = openComputerChat,
                ),
                onPlans = { openFromSidebar(Route.Plans) },
                onMemory = { openFromSidebar(Route.Memory) },
                onBrowser = { openFromSidebar(Route.Browser) },
                frames = if (nav.current == Route.Chat) app.taskState.frames else null,
                operationRun = app.taskState::run,
                chatActive = nav.current == Route.Chat || nav.current == Route.Personal,
                content = page,
            )
        } else page({})
    }
    }

    // 通话页盖在整棵导航上:全屏 Dialog,收起后宿主还在,服务保活的通话随时能亮回来
    VoiceCallHost(voiceCallDeps, voiceCallSignal + localVoiceCall, onGoConfigure = { gate ->
        // 标准通话缺的是听和说的模型,去「通话方式」;实时通话缺凭据,去电话页的语音设置
        nav.push(if (gate == jensen.poem.voicecall.ui.VoiceCallGateStage.NeedListenSpeak) Route.CallMode else Route.Calls)
    })

    var showLanguagePrompt by rememberSaveable { mutableStateOf(!AppLanguage.hasPrompted(context)) }
    if (showLanguagePrompt && onboarding == null) {
        LanguagePromptDialog(
            initial = AppLanguage.current(context),
            onConfirm = { lang ->
                showLanguagePrompt = false
                AppLanguage.markPrompted(context)
                AppLanguage.set(context, lang)
            },
            onDismiss = {
                showLanguagePrompt = false
                AppLanguage.markPrompted(context)
            },
        )
    }
}

/** 自身工具能打开的 Poem 顶层页;只给这几页,不给权限/root/开发者子页。 */
private fun jensen.poem.core.self.SelfScreen.route(): Route = when (this) {
    jensen.poem.core.self.SelfScreen.Chat -> Route.Chat
    jensen.poem.core.self.SelfScreen.Settings -> Route.Settings
    jensen.poem.core.self.SelfScreen.Memory -> Route.Memory
    jensen.poem.core.self.SelfScreen.Plans -> Route.Plans
    jensen.poem.core.self.SelfScreen.Browser -> Route.Browser
    jensen.poem.core.self.SelfScreen.Models -> Route.Models
    jensen.poem.core.self.SelfScreen.Usage -> Route.Usage
    jensen.poem.core.self.SelfScreen.Screens -> Route.Screens
    jensen.poem.core.self.SelfScreen.About -> Route.About
}
