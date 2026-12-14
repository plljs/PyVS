package jensen.poem.ui

import jensen.poem.ui.theme.PoemTheme

import jensen.poem.i18n.AppLanguage
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import jensen.poem.ui.components.KeyboardDismissArea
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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.produceState
import jensen.poem.confirm.ConfirmationNotifier
import jensen.poem.memory.MemoryRuntime
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.compose.ui.platform.LocalContext
import jensen.poem.cap.web.WebHandover
import jensen.poem.cap.web.WebSites
import jensen.poem.browser.UserBrowser
import jensen.poem.BuildConfig
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import jensen.poem.R
import jensen.poem.chat.SharedDraft
import jensen.poem.chat.SharedDraftStore
import jensen.poem.chat.SharedDraftImporter
import jensen.poem.PoemApp
import jensen.poem.about.Diagnostics
import jensen.poem.about.DiagnosticsCollector
import jensen.poem.about.PoemLinks
import jensen.poem.chat.ConversationStore
import jensen.poem.record.RunStore
import jensen.poem.replay.FileRouteStore
import jensen.poem.task.TaskService
import jensen.poem.core.knowledge.GuideCatalog
import jensen.poem.settings.Prerequisites
import jensen.poem.settings.ProviderStore
import jensen.poem.settings.SystemStatusMonitor
import jensen.poem.cap.phone.PhoneServices
import jensen.poem.cap.phone.setup.DeveloperSettings
import jensen.poem.cap.phone.setup.PairingNotifier
import jensen.poem.core.shell.BuiltinShellStatus
import jensen.poem.ui.theme.animationsOff
import jensen.poem.ui.theme.PoemAppTheme
import jensen.poem.ui.theme.appearanceDark
import jensen.poem.ui.theme.systemBarsFor

class MainActivity : ComponentActivity() {
    private lateinit var monitor: SystemStatusMonitor
    private var requestedConversation by mutableStateOf<String?>(null)
    private var requestedSharedDraft by mutableStateOf<SharedDraftRequest?>(null)
    private var requestedScreen by mutableStateOf<Route?>(null)
    private var requestedCallHistoryId by mutableStateOf<String?>(null)
    private var shareJob: Job? = null
    private var shareSerial = 0L
    private var shareInCurrent = false
    private var shareHandled = false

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
        if (savedInstanceState == null) (application as PoemApp).chat.cancelPendingSharedDraft()
        requestedConversation = intent.getStringExtra(EXTRA_OPEN_CONVERSATION)
        shareInCurrent = savedInstanceState?.getBoolean(STATE_SHARE_IN_CURRENT, false) ?: false
        shareHandled = savedInstanceState?.getBoolean(STATE_SHARE_HANDLED, false) ?: false
        if (savedInstanceState == null) receivePage(intent)
        if (!shareHandled) receiveShare(intent, inCurrentConversation = shareInCurrent)
        monitor = SystemStatusMonitor(this, PhoneServices.of(this).shellControl)
        val store = ProviderStore.get(this)
        setContent {
            // 外观按设置来,改了当场换;系统栏图标的深浅跟着界面
            val dark = appearanceDark()
            LaunchedEffect(dark) { systemBarsFor(dark) }
            PoemAppTheme(dark = dark, reduceMotion = animationsOff(this)) {
                // 在输入框外面点一下或拖动就收起键盘,全 App 统一
                KeyboardDismissArea(Modifier.fillMaxSize()) {
                    PoemRoot(store, monitor, ::perform, requestedConversation, { requestedConversation = null },
                        requestedScreen, requestedCallHistoryId, { requestedScreen = null },
                        requestedSharedDraft, onSharedDraftOpened = { accepted, draft ->
                            requestedSharedDraft = null
                            shareHandled = true
                            setIntent(Intent(this, MainActivity::class.java))
                            if (!accepted) {
                                (application as PoemApp).sharedDrafts.discard(draft.image)
                                Toast.makeText(this, R.string.share_draft_failed, Toast.LENGTH_SHORT).show()
                            }
                        })
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val app = application as PoemApp
        shareJob?.cancel()
        requestedConversation = intent.getStringExtra(EXTRA_OPEN_CONVERSATION)
        if (requestedConversation != null) app.chat.cancelPendingSharedDraft()
        requestedSharedDraft?.let { app.sharedDrafts.discard(it.draft.image) }
        requestedSharedDraft = null
        shareInCurrent = true
        shareHandled = false
        receivePage(intent)
        receiveShare(intent, inCurrentConversation = true)
    }

    private fun receivePage(intent: Intent) {
        requestedScreen = when {
            intent.getBooleanExtra(EXTRA_OPEN_TEACH, false) -> {
                (application as PoemApp).teach.prefill(intent.getStringExtra(EXTRA_TEACH_GOAL))
                Route.Teach
            }
            intent.getBooleanExtra(EXTRA_OPEN_CALLS, false) -> Route.Calls
            else -> null
        }
        requestedCallHistoryId = intent.getStringExtra(EXTRA_CALL_HISTORY_ID)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean(STATE_SHARE_IN_CURRENT, shareInCurrent)
        outState.putBoolean(STATE_SHARE_HANDLED, shareHandled)
    }

    private fun rejectShare() {
        shareHandled = true
        setIntent(Intent(this, MainActivity::class.java))
        Toast.makeText(this, R.string.share_draft_failed, Toast.LENGTH_SHORT).show()
    }

    private fun receiveShare(intent: Intent, inCurrentConversation: Boolean) {
        if (intent.action != Intent.ACTION_SEND) return
        shareJob?.cancel()
        val type = intent.type.orEmpty()
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty()
        if (text.length > SharedDraftStore.MAX_TEXT_CHARS) {
            rejectShare()
            return
        }
        when {
            type == "text/plain" -> {
                if (text.isBlank()) {
                    rejectShare()
                    return
                }
                requestedSharedDraft = SharedDraftRequest(SharedDraft("", text), ++shareSerial, inCurrentConversation)
            }
            type.startsWith("image/") -> {
                val uri = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                    else @Suppress("DEPRECATION") intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                if (uri == null || (intent.clipData?.itemCount ?: 0) > 1) {
                    rejectShare()
                    return
                }
                shareJob = lifecycleScope.launch {
                    val prepared = try {
                        SharedDraftImporter(this@MainActivity, (application as PoemApp).sharedDrafts).image(text, uri, type)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        null
                    }
                    if (prepared == null) rejectShare()
                    else requestedSharedDraft = SharedDraftRequest(prepared, ++shareSerial, inCurrentConversation)
                }
            }
            else -> rejectShare()
        }
    }

    override fun onStart() {
        super.onStart()
        monitor.start()
        // 每次打开都悄悄查一次新版本(两分钟内连着打开的只查一次),失败不吭声
        (application as PoemApp).updates.autoCheckInBackground()
        // 电脑连接开着、服务却不在(被系统停过、从后台没能起来):界面在前台时补起来
        (application as PoemApp).mcp.ensureRunning()
    }

    override fun onResume() {
        super.onResume()
        monitor.refresh()
    }

    override fun onStop() {
        monitor.stop()
        super.onStop()
    }

    override fun onDestroy() {
        shareJob?.cancel()
        // 还没绑到对话的私有副本随这次接收结束清掉;已接受的草稿由 CurrentChat 恢复,不在这里删除。
        requestedSharedDraft?.let { (application as PoemApp).sharedDrafts.discard(it.draft.image) }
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
            Fix.OpenPairingChannel -> openChannelSettings(PairingNotifier.ensureChannel(this).id)
            Fix.AddModel -> Unit // 设置页自己处理
            // 换页由 PoemRoot 处理
            Fix.OpenPhoneSetup, Fix.RepairPhoneHelper -> Unit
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

    companion object {
        private const val STATE_SHARE_IN_CURRENT = "poem_share_in_current"
        private const val STATE_SHARE_HANDLED = "poem_share_handled"
        const val EXTRA_OPEN_CONVERSATION = "open_conversation"
        const val EXTRA_OPEN_CALLS = "open_calls"
        const val EXTRA_CALL_HISTORY_ID = "call_history_id"
        const val EXTRA_OPEN_TEACH = "open_teach"
        const val EXTRA_TEACH_GOAL = "teach_goal"
        private const val TAG = "PoemMain"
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

/**
 * 页面切换:对话页是根,侧栏和设置等入口把页面压进 [NavStack],返回键和页面上的返回按钮都走 [NavStack.back]。
 * 各页面只通过回调进出,不知道彼此。
 */
private data class SharedDraftRequest(val draft: SharedDraft, val serial: Long, val inCurrentConversation: Boolean = false)

@Composable
private fun PoemRoot(store: ProviderStore, monitor: SystemStatusMonitor, activityFix: (Fix) -> Unit,
    requestedConversation: String?, onConversationOpened: () -> Unit,
    requestedScreen: Route?, requestedCallHistoryId: String?, onScreenOpened: () -> Unit,
    sharedDraft: SharedDraftRequest?, onSharedDraftOpened: (Boolean, SharedDraft) -> Unit) {
    val initialContext = LocalContext.current
    val personalStart = remember { jensen.poem.settings.FeatureFlags.get(initialContext).personalStart() }
    val nav = rememberNavStack(if (personalStart && requestedConversation == null && sharedDraft == null) Route.Personal else Route.Chat)
    var focusedCallHistoryId by rememberSaveable { mutableStateOf<String?>(null) }
    var filesFromDrawer by rememberSaveable { mutableStateOf(false) }
    var filesConversation by rememberSaveable { mutableStateOf<String?>(null) }
    // 从设置页「重新配对」进来时先回到配对一步
    var setupRepair by rememberSaveable { mutableStateOf(false) }
    // 首次上手正在走哪一步;为空时不在上手流程里。配置模型页从哪儿来就回哪儿去
    var onboarding by rememberSaveable { mutableStateOf<OnboardingStep?>(null) }
    val onFix: (Fix) -> Unit = { fix ->
        when (fix) {
            Fix.AddModel -> nav.push(Route.Models)
            Fix.OpenPhoneSetup, Fix.RepairPhoneHelper -> {
                setupRepair = fix == Fix.RepairPhoneHelper
                nav.push(Route.PhoneSetup)
            }
            else -> activityFix(fix)
        }
    }
    var runId by rememberSaveable { mutableStateOf<String?>(null) }
    var sourceRunId by rememberSaveable { mutableStateOf<String?>(null) }
    var sourceLegacyText by rememberSaveable { mutableStateOf<String?>(null) }
    val status by monitor.status.collectAsState()
    val roles by store.roles.collectAsState()
    val hasMain = roles.main != null
    val check = Prerequisites.check(status, hasMain)
    val context = LocalContext.current
    val app = context.applicationContext as PoemApp
    // 查到的新版本:侧栏、设置首页、关于页的红点都看它
    val updateState by app.updates.state.collectAsState()
    // 手机 / 电脑:选的哪一侧(记在本机)、打开着的电脑会话
    val computers = app.computers
    val side by computers.side.collectAsState()
    val accountList by computers.list.collectAsState()
    val accountSignedIn = remember(accountList, nav.current) { computers.hasRelay }
    var openComputerChat by rememberSaveable { mutableStateOf<String?>(null) }
    // 切到电脑一侧时开始读它的会话列表(切回手机就停)
    LaunchedEffect(side) { if (side == jensen.poem.computer.Side.Computer) computers.refresh() }
    LaunchedEffect(requestedConversation) {
        if (requestedConversation != null) {
            computers.select(jensen.poem.computer.Side.Phone)
            app.chat.openConversation(requestedConversation)
            nav.reset()
            onConversationOpened()
        }
    }
    LaunchedEffect(sharedDraft) {
        val draft = sharedDraft?.draft
        if (draft != null) {
            val accepted = app.chat.openSharedDraft(draft, inCurrentConversation = sharedDraft.inCurrentConversation)
            if (accepted) { computers.select(jensen.poem.computer.Side.Phone); nav.reset() }
            onSharedDraftOpened(accepted, draft)
        }
    }
    LaunchedEffect(requestedScreen, requestedCallHistoryId) {
        requestedScreen?.let { screen ->
            focusedCallHistoryId = requestedCallHistoryId
            nav.push(screen)
            onScreenOpened()
        }
    }
    // Service-side poem_* UI requests share the application's existing navigation.
    val selfRequest by app.selfUi.request.collectAsState()
    LaunchedEffect(selfRequest?.id) {
        val request = selfRequest ?: return@LaunchedEffect
        when {
            request.file != null -> if (!AttachFiles.openSent(context, request.file.conversationId, request.file.path))
                Toast.makeText(context, R.string.self_file_failed, Toast.LENGTH_SHORT).show()
            request.url != null -> {
                nav.push(Route.Browser)
                val browser = UserBrowser.of(context)
                val error = if (request.newTab) browser.openInNewTab(request.url, select = request.show) else browser.open(request.url)
                if (error != null) Toast.makeText(context, R.string.self_browser_failed, Toast.LENGTH_SHORT).show()
            }
            request.loginHost != null -> {
                nav.push(Route.Browser)
                UserBrowser.of(context).openFavorite(jensen.poem.browser.FavoriteSite(request.loginHost, loggedIn = false))
                    ?.let { Toast.makeText(context, R.string.self_browser_failed, Toast.LENGTH_SHORT).show() }
            }
            request.screen != null -> nav.push(request.screen.route())
        }
        app.selfUi.consumed(request.id)
    }
    val release = remember { Build.VERSION.RELEASE }
    // 结果卡片上点了「看看」:打开技能分段
    val memoryRuntime = remember { MemoryRuntime.of(context) }
    val phoneSetup = remember { PhoneServices.of(context).setupPrompt }
    val openMemory by memoryRuntime.openRequest.collectAsState()
    LaunchedEffect(openMemory) { if (openMemory != null) nav.push(Route.Memory) }
    // 第一次打开:欢迎 → 配置模型 → 手机操作;配过模型的跳过前两步,手机操作已就绪或看过引导的跳过最后一步
    val onboardingState = remember { OnboardingState(context) }
    fun onboardingInputs() = Onboarding.Inputs(
        hasMainModel = store.roles.value.main != null,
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
        if (onboarding == null && requestedConversation == null && requestedScreen == null && sharedDraft == null && nav.current != Route.Personal) Onboarding.start(onboardingInputs())?.let(::goOnboarding)
    }
    val phoneSetupNeeded by phoneSetup.needed.collectAsState()
    // 页面有自己的返回处理时(设置页里的子页、侧栏)由它们先接;这里只管退回上一页
    BackHandler(enabled = nav.canGoBack) { nav.back() }
    val back: () -> Unit = { nav.back() }
    // 聊天页离开组合树时保留列表位置和输入内容，返回设置页等子页面后原样恢复。
    val screenStates = rememberSaveableStateHolder()
    jensen.poem.ui.components.BackNavigationArea(enabled = nav.canGoBack) {
    when (nav.current) {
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
        Route.Chat, Route.Personal -> screenStates.SaveableStateProvider(nav.current.name) {
            // 对话页重新看得见(回到前台、从别的页面回来):补上别处存进来的轮次,接上别处开始的任务
            LifecycleStartEffect(Unit) {
                app.chat.refresh()
                onStopOrDispose {}
            }
            ChatWithDrawer(
                vm = app.chat,
                check = check,
                reduceMotion = PoemTheme.reduceMotion,
                conversations = { ConversationStore.shared(context).list(includeArchived = true) },
                conversationChanges = ConversationStore.shared(context).changes,
                conversationTitle = { ConversationStore.shared(context).title(it) },
                search = ConversationStore.shared(context).search,
                onPlans = { nav.pushFromDrawer(Route.Plans) },
                onPersonal = { computers.select(jensen.poem.computer.Side.Phone); nav.show(Route.Personal) },
                onFiles = { filesFromDrawer = true; filesConversation = app.chat.ui.value.conversationId; nav.pushFromDrawer(Route.Files) },
                onRegularChat = nav::reset,
                resetKey = nav.resetSerial,
                onMemory = { nav.pushFromDrawer(Route.Memory) },
                onSettings = { nav.pushFromDrawer(Route.Settings) },
                onAccount = { nav.pushFromDrawer(Route.Account) },
                accountSignedIn = accountSignedIn,
                onBrowser = { nav.pushFromDrawer(Route.Browser) },
                onScreens = { nav.pushFromDrawer(Route.Screens) },
                onAbout = { nav.pushFromDrawer(Route.About) },
                updateAvailable = AboutCopy.drawerDot(updateState),
                reopen = nav.reopenDrawer,
                onReopened = nav::drawerReopened,
                computer = jensen.poem.ui.ComputerDrawer(
                    hub = computers,
                    side = side,
                    onSide = computers::select,
                    onPair = { nav.pushFromDrawer(Route.ComputerPair) },
                    onOpen = { item -> openComputerChat = item.agentId },
                    openAgentId = openComputerChat,
                ),
            ) { openDrawer ->
                val chatId = openComputerChat
                if (side == jensen.poem.computer.Side.Computer) {
                    // 选了"电脑":正文换成电脑会话;还没打开任何会话时是一段说明
                    if (chatId != null && (computers.hasRelay || computers.openComputer != null)) {
                        val session = remember(chatId, computers.openComputer?.id, computers.hasRelay) { computers.session(chatId) }
                        val mode by session.mode.collectAsState()
                        val sc = rememberCoroutineScope()
                        val desktopChat = computers.hasRelay
                        jensen.poem.ui.ComputerChatScreen(
                            session, mode, openDrawer,
                            onFork = if (desktopChat) { mid -> sc.launch { runCatching { computers.forkComputerChat(chatId, mid) } }; Unit } else null,
                            onRollback = if (desktopChat) { mid -> sc.launch { runCatching { computers.rollbackComputerChat(chatId, mid) } }; Unit } else null,
                            onManageModels = if (desktopChat) ({ nav.push(Route.ComputerModels) }) else null,
                            chatId = chatId,
                        )
                    } else {
                        jensen.poem.ui.ComputerHomeHint(onOpenDrawer = openDrawer)
                    }
                } else if (nav.current == Route.Personal) PersonalAgentScreen(app.personal, app.voice, openDrawer,
                    onOpenTask = { id -> app.chat.openPersonalTask(id); nav.reset() }, memoryRuntime = memoryRuntime,
                    onModels = { nav.push(Route.Models) }, onPickSpeech = { nav.push(Route.SpeechModel) },
                    onOpenAccount = { nav.push(Route.Account) }, accountSignedIn = accountSignedIn) else ChatScreen(
                    vm = app.chat,
                    check = check,
                    frames = app.taskState.frames,
                    pipInput = app.taskState.pipInput,
                    pipSoundOn = app.taskState.pipSoundOn,
                    pipOperateEnabled = jensen.poem.settings.FeatureFlags.get(context).pipOperate(),
                    onOpenFiles = { filesFromDrawer = false; filesConversation = app.chat.ui.value.conversationId; nav.push(Route.Files) },
                    onOpenTeach = { hint -> app.teach.prefill(hint); nav.push(Route.Teach) },
                    webOpen = app.tasks.webScreenOpen,
                    reduceMotion = PoemTheme.reduceMotion,
                    onOpenDrawer = openDrawer,
                    onOpenAccount = { nav.push(Route.Account) },
                    accountSignedIn = accountSignedIn,
                    openSettings = { nav.push(Route.Settings) },
                    openRun = { runId = it; nav.push(Route.Run) },
                    phoneSetupNeeded = phoneSetupNeeded && status.builtinShell != BuiltinShellStatus.Running,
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
                )
            }
        }
        Route.ComputerPair -> jensen.poem.ui.ComputerPairScreen(
            computers, onBack = back,
            // 配好了:回到对话页,并切到电脑一侧看它的会话
            onDone = { computers.select(jensen.poem.computer.Side.Computer); nav.reset() },
        )
        Route.Settings -> {
            val autonomous by app.approvals.autonomous.collectAsState()
            SettingsScreen(store, status, release, onFix, onBack = back, onOpenMemory = { nav.push(Route.Memory) },
                onOpenModels = { nav.push(Route.Models) },
                onOpenComputerSettings = { nav.push(Route.ComputerSettings) },
                onOpenAccount = { nav.push(Route.Account) },
                accountSignedIn = accountSignedIn,
                autonomous = autonomous, onAutonomous = app.approvalControl::setAutonomous,
                updateVersion = updateState.update?.version, onOpenAbout = { nav.push(Route.About) },
                mcpServers = app.mcpServers, currentComputerChatId = openComputerChat)
        }
        Route.Account -> {
            var signedIn by remember { mutableStateOf(computers.hasRelay) }
            if (signedIn) {
                AccountScreen(computers, onBack = back,
                    onSignedOut = { signedIn = false }, onNeedLogin = { signedIn = false })
            } else {
                ComputerPairScreen(computers, onBack = back, onDone = { signedIn = true })
            }
        }
        Route.Models -> ModelsScreen(store, onBack = back, onOpenSpeech = { nav.push(Route.SpeechModel) }, onOpenUsage = { nav.push(Route.Usage) },
            computers = computers, onOpenComputerModels = { nav.push(Route.ComputerModels) }, onOpenComputerSettings = { nav.push(Route.ComputerSettings) })
        Route.ComputerSettings -> jensen.poem.ui.ComputerSettingsScreen(computers, onBack = back)
        Route.ComputerModels -> jensen.poem.ui.ComputerModelsScreen(computers, onBack = back)
        Route.Usage -> UsageScreen(app.usage, store, onBack = back, onOpenUrl = { openInBrowser(context, it) })
        Route.SpeechModel -> SpeechModelScreen(store, onBack = back)
        Route.About -> AboutScreen(
            versionName = BuildConfig.VERSION_NAME, build = BuildConfig.GIT_HASH, beta = BuildConfig.BETA,
            update = updateState,
            issueUrl = remember {
                PoemLinks.issueUrl(PoemLinks.Device(
                    Build.MANUFACTURER, Build.MODEL, Build.VERSION.RELEASE, Build.VERSION.SDK_INT,
                    BuildConfig.VERSION_NAME, BuildConfig.GIT_HASH,
                ))
            },
            onCheck = app.updates::checkInBackground,
            onOpenUrl = { openInBrowser(context, it) },
            onSaveQr = { jensen.poem.about.QrImage.saveToPictures(context) },
            onOpenLicense = { nav.push(Route.License) },
            onBack = back,
            diagnostics = {
                Diagnostics.render(DiagnosticsCollector.collect(context, status))
            },
        )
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
                    )
                }
            }
            vm?.let { m ->
                // 从结果卡片的「看看」进来:直接看技能分段
                LaunchedEffect(m) { if (memoryRuntime.openRequest.value != null) m.select(Segment.Skills) }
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
        Route.Teach -> TeachScreen(app.teach, onBack = back, onOpenDrafts = {
            memoryRuntime.requestOpen(jensen.poem.memory.MemoryOpen(app.teach.ui.value.session?.draftId))
            nav.push(Route.Memory)
        })
        Route.Calls -> CallSettingsScreen(app.calls, onBack = back, standalone = true, initialHistoryCallId = focusedCallHistoryId)
        Route.Screens -> ScreensScreen(app.taskState, onBack = back, onOpenConversation = {
            app.chat.openConversation(it)
            nav.reset()
        })
    }
}

}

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
