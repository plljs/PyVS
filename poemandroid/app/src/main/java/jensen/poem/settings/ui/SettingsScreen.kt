package jensen.poem.settings.ui

import android.app.ActivityManager
import androidx.activity.compose.BackHandler
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import jensen.poem.BuildConfig
import jensen.poem.R
import jensen.poem.cap.phone.a11y.ScreenAccessibility
import jensen.poem.cap.sandbox.SandboxState
import jensen.poem.cap.web.WebProxy
import jensen.poem.capsule.CapsuleMode
import jensen.poem.capsule.CapsuleSetup
import jensen.poem.core.agent.SpeedFlags
import jensen.poem.core.cap.sandbox.SandboxStatus
import jensen.poem.core.model.ModelRole
import jensen.poem.core.device.shell.BuiltinShellStatus
import jensen.poem.i18n.AppLanguage
import jensen.poem.i18n.tr
import jensen.poem.i18n.trPlural
import jensen.poem.record.RunStore
import jensen.poem.settings.AccessibilityState
import jensen.poem.settings.FeatureFlags
import jensen.poem.settings.NetProxyStore
import jensen.poem.settings.Prerequisites
import jensen.poem.settings.Problem
import jensen.poem.settings.ProviderConnection
import jensen.poem.settings.ProviderStore
import jensen.poem.settings.SystemStatus
import jensen.poem.settings.WebSearchConfig
import jensen.poem.settings.WebSearchSettings
import jensen.poem.settings.configFor
import jensen.poem.settings.notificationOverview
import jensen.poem.settings.setVisionGroundingVerified
import jensen.poem.task.ParallelCapability
import jensen.poem.ui.components.ButtonKind
import jensen.poem.ui.components.ButtonSize
import jensen.poem.ui.components.GroupCard
import jensen.poem.ui.components.GroupLabel
import jensen.poem.ui.components.ListRow
import jensen.poem.ui.components.PoemButton
import jensen.poem.ui.components.PoemDialog
import jensen.poem.ui.components.PoemSwitch
import jensen.poem.ui.components.PageScaffold
import jensen.poem.ui.components.PillTone
import jensen.poem.ui.components.RowChevron
import jensen.poem.ui.components.RowValue
import jensen.poem.ui.components.StateCard
import jensen.poem.ui.components.StatusPill
import jensen.poem.ui.components.TileTone
import jensen.poem.ui.theme.PoemIcons
import jensen.poem.ui.theme.PoemTheme
import jensen.poem.wechat.WechatConnectionState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import jensen.poem.about.ui.AboutCopy
import jensen.poem.about.ui.TrailingValue
import jensen.poem.backup.ui.BackupScreen
import jensen.poem.calls.ui.CallSettingsScreen
import jensen.poem.capsule.ui.CapsuleScreen
import jensen.poem.capsule.ui.CapsuleSettingsCopy
import jensen.poem.chat.ui.AutoArchiveDialog
import jensen.poem.files.ui.DeviceDirectoriesScreen
import jensen.poem.mcp.ui.McpScreen
import jensen.poem.mcp.ui.McpServersScreen
import jensen.poem.memory.ui.Link
import jensen.poem.plugin.ui.PluginsScreen
import jensen.poem.selfcheck.ui.SelfCheckScreen
import jensen.poem.settings.ui.models.edit
import jensen.poem.settings.ui.models.refresh
import jensen.poem.task.ui.RecommendedTasksScreen
import jensen.poem.task.ui.RunStatsScreen
import jensen.poem.task.ui.SavedChecklistsScreen
import jensen.poem.ui.openInBrowser
import jensen.poem.wechat.ui.WechatEntryStatus
import jensen.poem.wechat.ui.WechatSettingsScreen
import jensen.poem.workflow.ui.WorkflowsScreen

private const val SHIZUKU_SETUP_GUIDE_URL = "https://shizuku.rikka.app/guide/setup/"

/** 设置里能进入的子页面;[Home] 是设置首页,[Advanced] 集中放置连接、维护和工程能力。 */
private enum class SettingsPage { Home, WakeWord, Advanced, AppAccess, SmsLogin, PhoneOps, Calls, Wechat, DuringWork, AppPace, Capsule, Language, Notifications, Recommendations, Checklists, Workflows, Sandbox, Plugins, EnvVars, Recovery, SelfCheck, ComputerAccess, McpServers, Root, Developer, DeviceDirectories, RunStats, Proactive, Backup }

/**
 * 设置页:总状态卡 + 常用 / 我的数据 / 其他。高级与其他只增加一层,各子页返回来时的页面。
 * 模型页由 [onOpenModels]、记忆与数据由 [onOpenMemory]、关于页由 [onOpenAbout] 交给 Activity。
 * 修复动作由 [onFix] 交给 Activity 去做(请求权限、跳转系统设置)。
 */
@Composable
fun SettingsScreen(
    store: ProviderStore,
    status: SystemStatus,
    androidRelease: String,
    onFix: (Fix) -> Unit,
    onBack: () -> Unit,
    onOpenModels: () -> Unit,
    onOpenMemory: (() -> Unit)? = null,
    onOpenBrowser: () -> Unit = {},
    onOpenFiles: () -> Unit = {},
    onOpenPersonal: () -> Unit = {},
    onOpenPlans: () -> Unit = {},
    /** 任务运行里的「自主模式」:当前值和换它的办法。 */
    autonomous: Boolean = false,
    onAutonomous: (Boolean) -> Unit = {},
    /** 查到的新版本号;有它时「关于 Poem」一行写「x 可更新」带红点。 */
    updateVersion: String? = null,
    onOpenAbout: () -> Unit = {},
    /** 通话设置迁移后打开统一语音模型目录。 */
    onOpenVoiceCatalog: () -> Unit = {},
    /** 外部 MCP server 设置(outbound);为空时不显示入口。 */
    mcpServers: jensen.poem.settings.McpServerStore? = null,
    /** 人格设置;为空时不显示入口。 */
    onOpenPersonas: (() -> Unit)? = null,
    openPhoneOps: Boolean = false,
    onPhoneOpsOpened: () -> Unit = {},
    onOpenComputerSettings: (() -> Unit)? = null,
    onOpenAccount: (() -> Unit)? = null,
    accountSignedIn: Boolean = false,
    currentComputerChatId: String? = null,
) {
    val configs by store.configs.collectAsState()
    val roles by store.roles.collectAsState()
    val groups by store.groups.collectAsState()
    // 开发者选项里的「看图定位已验证」跟着看图模型(看图用主模型时是主模型那条配置)
    val visionConfig = remember(configs, roles) { store.configFor(ModelRole.Vision) }
    var page by rememberSaveable { mutableStateOf(if (openPhoneOps) SettingsPage.PhoneOps else SettingsPage.Home) }
    var explaining by remember { mutableStateOf<Problem?>(null) }
    // 「完全退出」先问一句:任务、胶囊和通知都会停
    var confirmingQuit by remember { mutableStateOf(false) }

    LaunchedEffect(openPhoneOps) {
        if (openPhoneOps) {
            page = SettingsPage.PhoneOps
            onPhoneOpsOpened()
        }
    }

    fun fix(f: Fix) = when (f) {
        Fix.AddModel -> onOpenModels()
        Fix.OpenPhoneOps -> page = SettingsPage.PhoneOps
        else -> onFix(f)
    }
    val onProblem: (Problem) -> Unit = { p -> StatusCopy.directFix(p)?.let(::fix) ?: run { explaining = p } }

    // 并行任务的上限只在实验开关 parallelTasks 打开时出现;设备能力按此刻算,第二块屏建失败过就按失败算
    val context = LocalContext.current
    val recommendedTasks = remember { (context.applicationContext as jensen.poem.PoemApp).recommendedTasks }
    val savedChecklists = remember { (context.applicationContext as jensen.poem.PoemApp).savedChecklists }
    val workflows = remember { (context.applicationContext as jensen.poem.PoemApp).workflows }
    val shellManager = remember { jensen.poem.cap.phone.PhoneServices.of(context).shellManager }
    val root = remember { shellManager.root }
    val rootState by root.state.collectAsState()
    LaunchedEffect(Unit) { root.refresh() }
    val wechat = remember { (context.applicationContext as jensen.poem.PoemApp).wechat }
    val wechatState by wechat.state.collectAsState()
    val wakeActive by jensen.poem.voice.WakeWordService.active.collectAsState()
    val micPermission = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) jensen.poem.voice.WakeWordService.start(context)
    }
    val toggleWake: () -> Unit = {
        if (wakeActive) jensen.poem.voice.WakeWordService.stop(context)
        else if (context.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) == android.content.pm.PackageManager.PERMISSION_GRANTED)
            jensen.poem.voice.WakeWordService.start(context)
        else micPermission.launch(android.Manifest.permission.RECORD_AUDIO)
        Unit
    }
    var fullscreenFallbackOn by remember { mutableStateOf(FeatureFlags.get(context).fullscreenFallbackEnabled()) }
    var fullscreenFallbackSeconds by remember { mutableIntStateOf(FeatureFlags.get(context).fullscreenFallbackSeconds()) }
    val flags = remember { FeatureFlags.get(context) }
    var personalStart by remember { mutableStateOf(flags.personalStart()) }
    var parallelMax by remember { mutableIntStateOf(flags.parallelMax()) }
    var keepScreenOn by remember { mutableStateOf(flags.keepScreenOn()) }
    val pocketPrefs = remember { context.getSharedPreferences(jensen.poem.pocket.PocketGuardManager.PREFS, 0) }
    var pocketGuard by remember { mutableStateOf(pocketPrefs.getBoolean(jensen.poem.pocket.PocketGuardManager.ENABLED, false)) }
    var pocketCompletionLock by remember { mutableStateOf(pocketPrefs.getBoolean(jensen.poem.pocket.PocketGuardManager.LOCK_ON_COMPLETION, false)) }
    var showTaskCost by remember { mutableStateOf(flags.showTaskCost()) }
    var muteTarget by remember { mutableStateOf(flags.muteTarget()) }
    var operatingPace by remember { mutableStateOf(flags.operatingPace()) }
    var stepLimit by remember { mutableStateOf(flags.taskStepLimit()) }
    var triggerRunMinutes by remember { mutableStateOf(flags.triggerRunMinutes()) }
    var sandboxBudgetMinutes by remember { mutableStateOf(flags.sandboxBudgetMinutes()) }
    var attachmentMaxMb by remember { mutableStateOf(flags.attachmentMaxMb()) }
    var workspaceMaxGb by remember { mutableStateOf(flags.workspaceMaxGb()) }
    var tokenBudget by remember { mutableStateOf(flags.taskTokenBudget()) }
    var selfConfig by remember { mutableStateOf(flags.selfConfig()) }
    var selfOperate by remember { mutableStateOf(flags.selfOperate()) }
    var deviceFiles by remember { mutableStateOf(flags.deviceFiles()) }
    var pipOperate by remember { mutableStateOf(flags.pipOperate()) }
    var externalSchedule by remember { mutableStateOf(flags.externalSchedule()) }
    var autoArchiveDays by remember { mutableStateOf(flags.autoArchiveDays()) }
    var editingAutoArchive by remember { mutableStateOf(false) }
    val capsuleMode by remember(flags) { flags.capsuleModeChanges() }.collectAsState(flags.capsuleMode())
    var capsuleIdleOpacity by remember { mutableStateOf(flags.capsuleIdleOpacity()) }
    var capsuleCardScale by remember { mutableStateOf(flags.capsuleCardScale()) }
    // 换语言时界面会重建,这里每次进来读一次即可
    val language = remember { AppLanguage.current(context) }
    val runtimeLimit by (context.applicationContext as jensen.poem.PoemApp).taskState.parallelLimit.collectAsState()
    var speed by remember { mutableStateOf(flags.speedFlags()) }
    val scope = rememberCoroutineScope()
    val sandboxStatus by remember { SandboxState.get(context) }.status.collectAsState()
    // 网络代理:只在这里改;读设置要解密、看浏览器支不支持要加载 WebView,都放到后台
    val proxies = remember { NetProxyStore.get(context) }
    var proxy by remember { mutableStateOf<String?>(null) }
    var browserProxy by remember { mutableStateOf<WebProxy.Mode?>(null) }
    var editingProxy by remember { mutableStateOf(false) }
    LaunchedEffect(proxy) {
        if (proxy == null) proxy = withContext(Dispatchers.IO) { proxies.get() }
        browserProxy = withContext(Dispatchers.IO) { WebProxy.mode() }
    }
    val searchSettings = remember { WebSearchSettings.get(context) }
    var webSearch by remember { mutableStateOf<WebSearchConfig?>(null) }
    var editingSearch by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { webSearch = withContext(Dispatchers.IO) { searchSettings.get() } }
    val mcp = remember { (context.applicationContext as jensen.poem.PoemApp).mcp }
    val mcpNetworkOn by mcp.settings.enabled.collectAsState()
    val mcpUsbOn by mcp.usb.enabled.collectAsState()
    val mcpOn = mcpNetworkOn || mcpUsbOn
    val pluginRegistry = remember { (context.applicationContext as jensen.poem.PoemApp).plugins }
    val pluginRecords by pluginRegistry.plugins.collectAsState()
    val parallel = if (!speed.parallelTasks) null else ParallelSetting(
        parallelMax,
        ParallelCapability.detect(
            status.sdkInt, context.getSystemService(ActivityManager::class.java).isLowRamDevice, parallelMax,
            secondDisplayFailed = runtimeLimit.reason == ParallelCapability.SECOND_DISPLAY_FAILED,
        ),
    )
    // 开发者选项只在调试版和性能测试版里列出:发布版的各开关按评测结果统一定默认值。
    // 主动能力不在里面:入口在设置首页,每个版本都有,默认关着
    val showDeveloper = jensen.poem.record.DetailedTraces.supportedBuild
    val toHome = { page = SettingsPage.Home }
    val toAdvanced = { page = SettingsPage.Advanced }
    val back = {
        page = when (page) {
            SettingsPage.RunStats, SettingsPage.DeviceDirectories -> SettingsPage.Developer
            SettingsPage.SelfCheck -> SettingsPage.Recovery
            SettingsPage.Sandbox, SettingsPage.Recovery, SettingsPage.ComputerAccess,
            SettingsPage.McpServers, SettingsPage.Root, SettingsPage.Developer, SettingsPage.EnvVars -> SettingsPage.Advanced
            SettingsPage.AppPace -> SettingsPage.DuringWork
            else -> SettingsPage.Home
        }
    }

    if (page != SettingsPage.Home) BackHandler { back() }

    val visiblePage = when {
        !showDeveloper && (page == SettingsPage.Developer || page == SettingsPage.DeviceDirectories || page == SettingsPage.RunStats) -> SettingsPage.Home
        page == SettingsPage.Root && !rootState.suPresent -> SettingsPage.Advanced
        else -> page
    }
    when (visiblePage) {
        SettingsPage.Home -> SettingsContent(
            status = status, androidRelease = androidRelease,
            mainModel = roles.main?.let { id -> configs.firstOrNull { it.id == id } }?.let(ProviderConnection::displayName)
                ?: roles.mainGroup?.let { id -> groups.firstOrNull { it.id == id }?.name },
            onBack = onBack, onProblem = onProblem, onOpenModels = onOpenModels, onOpenComputerSettings = onOpenComputerSettings,
            onOpenAccount = onOpenAccount,
            accountSignedIn = accountSignedIn,
            wakeActive = wakeActive, onWakeToggle = { page = SettingsPage.WakeWord },
            onOpenPhoneOps = { page = SettingsPage.PhoneOps },
            onOpenCalls = { page = SettingsPage.Calls },
            wechatState = wechatState, wechatBound = wechat.store.account() != null,
            onOpenWechat = { page = SettingsPage.Wechat },
            onOpenProactive = { page = SettingsPage.Proactive },
            onOpenAppAccess = { page = SettingsPage.AppAccess },
            onOpenSmsLogin = { page = SettingsPage.SmsLogin },
            onOpenDuringWork = { page = SettingsPage.DuringWork },
            capsuleMode = capsuleMode, onOpenCapsule = { page = SettingsPage.Capsule },
            onOpenNotifications = { page = SettingsPage.Notifications },
            language = language, onOpenLanguage = { page = SettingsPage.Language },
            personalStart = personalStart,
            onPersonalStart = { flags.setPersonalStart(it); personalStart = it },
            autoArchiveDays = autoArchiveDays,
            onOpenAutoArchive = { editingAutoArchive = true },
            onOpenMemory = onOpenMemory,
            onOpenBackup = { page = SettingsPage.Backup },
            onOpenRecommendations = { page = SettingsPage.Recommendations },
            onOpenPersonas = onOpenPersonas,
            onOpenAdvanced = { page = SettingsPage.Advanced },
            onOpenBrowser = onOpenBrowser,
            onOpenFiles = onOpenFiles,
            onOpenPersonal = onOpenPersonal,
            onOpenPlans = onOpenPlans,
            versionName = BuildConfig.VERSION_NAME, updateVersion = updateVersion, onOpenAbout = onOpenAbout,
        )
        SettingsPage.Advanced -> AdvancedSettingsContent(
            proxy = proxy, proxyNote = proxy?.let { NetProxyCopy.subtitle(it, browserProxy) }, onOpenProxy = { editingProxy = true },
            webSearch = webSearch, onOpenWebSearch = { editingSearch = true },
            sandbox = sandboxStatus, onOpenSandbox = { page = SettingsPage.Sandbox },
            pluginsCount = pluginRecords.size, onOpenPlugins = { page = SettingsPage.Plugins },
            onOpenEnvVars = { page = SettingsPage.EnvVars },
            showRecovery = status.sdkInt >= Prerequisites.MIN_SDK, onOpenRecovery = { page = SettingsPage.Recovery },
            computerAccess = mcpOn, onOpenComputerAccess = { page = SettingsPage.ComputerAccess },
            mcpServersCount = mcpServers?.servers?.value?.size, onOpenMcpServers = { page = SettingsPage.McpServers },
            showRoot = rootState.suPresent, rootCommands = rootState.commands, onOpenRoot = { page = SettingsPage.Root },
            showDeveloper = showDeveloper, onOpenDeveloper = { page = SettingsPage.Developer },
            onBack = toHome,
            onQuit = { confirmingQuit = true },
        )
        SettingsPage.AppAccess -> AppAccessScreen(onBack = toHome)
        SettingsPage.SmsLogin -> SmsLoginSettingsScreen(onBack = toHome)
        SettingsPage.WakeWord -> jensen.poem.ui.WakeWordSettingsScreen(wakeActive, toggleWake, onBack = toHome)
        SettingsPage.Wechat -> WechatSettingsScreen(wechat, onBack = toHome, currentComputerChatId = currentComputerChatId)
        SettingsPage.PhoneOps -> PhoneOpsScreen(
            status, androidRelease, onProblem,
            onRepair = { onFix(Fix.RepairPhoneHelper) }, onUnpair = { onFix(Fix.UnpairPhoneHelper) }, onBack = toHome,
            onSelectTransport = { shellManager.engine.selectTransport(it) },
            onGrantShizuku = {
                if (!shellManager.shizuku.openGrantPermissionOrApp(context)) {
                    openInBrowser(context, SHIZUKU_SETUP_GUIDE_URL)
                }
            },
            onOpenShizukuGuide = { openInBrowser(context, SHIZUKU_SETUP_GUIDE_URL) },
            onRefreshShizuku = { shellManager.refreshShizukuAsync() },
        )
        SettingsPage.Calls -> CallSettingsScreen((context.applicationContext as jensen.poem.PoemApp).calls, onBack = toHome, onOpenVoiceCatalog = onOpenVoiceCatalog)
        SettingsPage.Notifications -> NotificationsScreen(status, onFix = ::fix, onBack = back)
        SettingsPage.DuringWork -> DuringWorkScreen(
            keepScreenOn, onKeepScreenOn = { flags.setKeepScreenOn(it); keepScreenOn = it },
            muteTarget, onMuteTarget = { flags.setMuteTarget(it); muteTarget = it },
            parallel, onParallelMax = { flags.setParallelMax(it); parallelMax = it }, onBack = toHome,
            autonomous = autonomous, onAutonomous = onAutonomous,
            operatingPace = operatingPace, onOperatingPace = { flags.setOperatingPace(it); operatingPace = it },
            stepLimit = stepLimit, onStepLimit = { flags.setTaskStepLimit(it); stepLimit = it },
            triggerRunMinutes = triggerRunMinutes, onTriggerRunMinutes = { flags.setTriggerRunMinutes(it); triggerRunMinutes = it },
            sandboxBudgetMinutes = sandboxBudgetMinutes, onSandboxBudgetMinutes = { flags.setSandboxBudgetMinutes(it); sandboxBudgetMinutes = it },
            attachmentMaxMb = attachmentMaxMb, onAttachmentMaxMb = { flags.setAttachmentMaxMb(it); attachmentMaxMb = it },
            workspaceMaxGb = workspaceMaxGb, onWorkspaceMaxGb = { flags.setWorkspaceMaxGb(it); workspaceMaxGb = it },
            tokenBudget = tokenBudget, onTokenBudget = { flags.setTaskTokenBudget(it); tokenBudget = it },
            showTaskCost = showTaskCost, onShowTaskCost = { flags.setShowTaskCost(it); showTaskCost = it },
            pocketGuard = pocketGuard, onPocketGuard = { pocketPrefs.edit().putBoolean(jensen.poem.pocket.PocketGuardManager.ENABLED, it).apply(); pocketGuard = it },
            pocketCompletionLock = pocketCompletionLock, onPocketCompletionLock = { pocketPrefs.edit().putBoolean(jensen.poem.pocket.PocketGuardManager.LOCK_ON_COMPLETION, it).apply(); pocketCompletionLock = it },
            selfConfig = selfConfig, onSelfConfig = { flags.setSelfConfig(it); selfConfig = it },
            selfOperate = selfOperate, onSelfOperate = { flags.setSelfOperate(it); selfOperate = it },
            pipOperate = pipOperate, onPipOperate = { flags.setPipOperate(it); pipOperate = it },
            externalSchedule = externalSchedule, onExternalSchedule = { flags.setExternalSchedule(it); externalSchedule = it },
            onOpenAppPace = { page = SettingsPage.AppPace },
            deviceAccess = (context.applicationContext as jensen.poem.PoemApp).deviceAccess.settings,
        )
        SettingsPage.AppPace -> AppPaceScreen(operatingPace, flags, onBack = { page = SettingsPage.DuringWork })
        SettingsPage.Language -> LanguageScreen(language, onLanguage = { AppLanguage.set(context, it) }, onBack = toHome)
        SettingsPage.Recommendations -> RecommendedTasksScreen(recommendedTasks, onBack = toHome,
            onOpenChecklists = { page = SettingsPage.Checklists },
            onOpenWorkflows = { page = SettingsPage.Workflows })
        SettingsPage.Checklists -> SavedChecklistsScreen(savedChecklists, onBack = toHome)
        SettingsPage.Workflows -> WorkflowsScreen(workflows, onBack = toHome)
        SettingsPage.Capsule -> CapsuleScreen(
            capsuleMode, onMode = {
                flags.setCapsuleMode(it)
                if (CapsuleSetup.needsAccessibility(it, ScreenAccessibility.instance.value != null)) onFix(Fix.OpenAccessibility)
            }, onBack = toHome,
            idleOpacity = capsuleIdleOpacity,
            onIdleOpacity = { flags.setCapsuleIdleOpacity(it); capsuleIdleOpacity = it },
            cardScale = capsuleCardScale,
            onCardScale = { flags.setCapsuleCardScale(it); capsuleCardScale = it },
        )
        SettingsPage.Plugins -> PluginsScreen(pluginRegistry, onBack = toHome)
        SettingsPage.EnvVars -> EnvVarSettingsScreen(remember { jensen.poem.settings.EnvVarStore.get(context) }, onBack = toAdvanced)
        SettingsPage.Sandbox -> SandboxScreen(onBack = toAdvanced)
        SettingsPage.Recovery -> RecoveryScreen(onBack = toAdvanced, onOpenSelfCheck = { page = SettingsPage.SelfCheck })
        SettingsPage.SelfCheck -> SelfCheckScreen(status, onBack = back)
        SettingsPage.ComputerAccess -> McpScreen(mcp, onBack = toAdvanced)
        SettingsPage.McpServers -> mcpServers?.let { McpServersScreen(it, onBack = toAdvanced) }
        SettingsPage.Root -> RootScreen(helperRow = status.sdkInt >= Prerequisites.MIN_SDK, onBack = toAdvanced)
        SettingsPage.Developer -> DeveloperOptionsScreen(
            speed, onSpeed = { flags.setSpeed(it); speed = it }, onBack = toAdvanced,
            deviceFiles = deviceFiles, onDeviceFiles = { flags.setDeviceFiles(it); deviceFiles = it },
            grounding = visionConfig?.let { GroundingSetting(it.model, it.capabilities.groundingVerified) },
            onGrounding = { verified -> scope.launch { withContext(Dispatchers.IO) { store.setVisionGroundingVerified(verified) } } },
            onOpenRunStats = { page = SettingsPage.RunStats },
            onDeviceDirectories = { page = SettingsPage.DeviceDirectories },
            fullscreenFallbackOn = fullscreenFallbackOn, onFullscreenFallbackOn = { FeatureFlags.get(context).setFullscreenFallbackEnabled(it); fullscreenFallbackOn = it },
            fullscreenFallbackSeconds = fullscreenFallbackSeconds,
            onFullscreenFallbackSeconds = { FeatureFlags.get(context).setFullscreenFallbackSeconds(it); fullscreenFallbackSeconds = FeatureFlags.get(context).fullscreenFallbackSeconds() },
        )
        SettingsPage.DeviceDirectories -> DeviceDirectoriesScreen(
            remember { jensen.poem.settings.DeviceDirectoryStore.get(context) },
            remember { jensen.poem.cap.phone.PhoneServices.of(context).hub },
            onBack = { page = SettingsPage.Developer },
        )
        SettingsPage.RunStats -> RunStatsScreen(remember { RunStore(context).metrics }, onBack = back)
        SettingsPage.Proactive -> jensen.poem.proactive.ProactiveScreen(onBack = back)
        SettingsPage.Backup -> BackupScreen(onBack = toHome)
    }

    if (editingProxy) NetProxyDialog(
        initial = proxy.orEmpty(),
        onDismiss = { editingProxy = false },
        onSave = { v ->
            scope.launch {
                withContext(Dispatchers.IO) { proxies.set(v) }
                proxy = v.trim()
                editingProxy = false
            }
        },
    )

    if (editingSearch) WebSearchDialog(
        initial = webSearch ?: WebSearchConfig(),
        onDismiss = { editingSearch = false },
        onSave = { config ->
            scope.launch {
                withContext(Dispatchers.IO) { searchSettings.set(config) }
                webSearch = searchSettings.get()
                editingSearch = false
            }
        },
    )

    explaining?.let { p ->
        val e = StatusCopy.explain(p, androidRelease)
        PoemDialog(
            onDismissRequest = { explaining = null },
            title = { Text(e.title) },
            text = {
                Column {
                    Text(e.body)
                    e.secondaryAction?.let { (label, destination) ->
                        TextButton(onClick = {
                            explaining = null
                            fix(destination)
                        }) { Text(label) }
                    }
                }
            },
            confirmButton = {
                if (e.action != null && e.fix != null) {
                    TextButton({ explaining = null; fix(e.fix) }) { Text(e.action) }
                } else {
                    TextButton({ explaining = null }) { Text(stringResource(R.string.ok_got_it)) }
                }
            },
            dismissButton = if (e.fix != null) ({ TextButton({ explaining = null }) { Text(stringResource(R.string.cancel)) } }) else null,
        )
    }

    if (confirmingQuit) {
        AlertDialog(
            onDismissRequest = { confirmingQuit = false },
            title = { Text(stringResource(R.string.quit_title)) },
            text = { Text(stringResource(R.string.quit_confirm_body)) },
            confirmButton = {
                TextButton({ confirmingQuit = false; jensen.poem.PoemQuit.quit(context) }) {
                    Text(stringResource(R.string.quit_confirm_action), color = PoemTheme.colors.bad)
                }
            },
            dismissButton = { TextButton({ confirmingQuit = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }

    if (editingAutoArchive) {
        AutoArchiveDialog(
            current = autoArchiveDays,
            onPick = { days ->
                flags.setAutoArchiveDays(days)
                autoArchiveDays = days
                editingAutoArchive = false
                // 选完马上按新设置跑一次,老对话立刻进归档
                (context.applicationContext as jensen.poem.PoemApp).autoArchiveNow()
            },
            onDismiss = { editingAutoArchive = false },
        )
    }
}

/** 不带状态的设置首页,便于测试。首页只列常用入口,高级能力统一从 [onOpenAdvanced] 进入。 */
@Composable
fun SettingsContent(
    status: SystemStatus,
    androidRelease: String,
    /** 当前主模型的名字;没有可用的主模型时为空。 */
    mainModel: String?,
    onBack: () -> Unit,
    onProblem: (Problem) -> Unit,
    onOpenModels: () -> Unit,
    onOpenPhoneOps: () -> Unit = {},
    onOpenCalls: () -> Unit = {},
    wechatState: WechatConnectionState = WechatConnectionState.NeedsBinding,
    wechatBound: Boolean = false,
    onOpenWechat: () -> Unit = {},
    /** 「主动能力」的入口,在「微信」和「任务运行」之间。 */
    onOpenProactive: () -> Unit = {},
    onOpenAppAccess: () -> Unit = {},
    onOpenSmsLogin: () -> Unit = {},
    onOpenDuringWork: () -> Unit = {},
    wakeActive: Boolean? = null,
    onWakeToggle: () -> Unit = {},
    onOpenComputerSettings: (() -> Unit)? = null,
    onOpenAccount: (() -> Unit)? = null,
    accountSignedIn: Boolean = false,
    /** 悬浮胶囊此刻的选择,写在「悬浮胶囊」一行的右边。 */
    capsuleMode: CapsuleMode = CapsuleMode.DEFAULT,
    onOpenCapsule: () -> Unit = {},
    onOpenNotifications: () -> Unit = {},
    /** 此刻选的界面语言,写在「语言与外观」一行的右边。 */
    language: AppLanguage = AppLanguage.System,
    onOpenLanguage: () -> Unit = {},
    onOpenMemory: (() -> Unit)? = null,
    onOpenBackup: (() -> Unit)? = null,
    onOpenRecommendations: () -> Unit = {},
    onOpenPersonas: (() -> Unit)? = null,
    onOpenAdvanced: () -> Unit = {},
    onOpenBrowser: () -> Unit = {},
    onOpenFiles: () -> Unit = {},
    onOpenPersonal: () -> Unit = {},
    onOpenPlans: () -> Unit = {},
    versionName: String = "",
    updateVersion: String? = null,
    onOpenAbout: () -> Unit = {},
    personalStart: Boolean = false,
    onPersonalStart: ((Boolean) -> Unit)? = null,
    /** 自动归档:多久没有新消息的对话自动归档;0 表示关闭。 */
    autoArchiveDays: Int = 0,
    onOpenAutoArchive: () -> Unit = {},
) {
    val check = Prerequisites.check(status, hasMainModel = mainModel != null)
    PageScaffold(stringResource(R.string.settings_title), onBack) {
        StatusSummary(check, onProblem)
        onOpenAccount?.let { jensen.poem.ui.PoemAccountCard(accountSignedIn, it, Modifier.padding(bottom = 16.dp)) }

        GroupLabel(stringResource(R.string.settings_model))
        GroupCard {
            ListRow(PoemIcons.Spark, stringResource(R.string.settings_model), first = true, onClick = onOpenModels) {
                RowValue(mainModel ?: stringResource(R.string.settings_not_set))
                RowChevron()
            }
            onOpenComputerSettings?.let { open ->
                ListRow(PoemIcons.Desktop, stringResource(R.string.cs_title), stringResource(R.string.cs_entry_sub), onClick = open) { RowChevron() }
            }
        }

        GroupLabel(stringResource(R.string.settings_capabilities))
        GroupCard {
            ListRow(PoemIcons.Phone, stringResource(R.string.settings_phone_ops), first = true, onClick = onOpenPhoneOps) {
                PhoneOpsPill(status)
                RowChevron()
            }
            ListRow(PoemIcons.Clock, stringResource(R.string.drawer_plans), onClick = onOpenPlans) { RowChevron() }
            ListRow(PoemIcons.Globe, stringResource(R.string.drawer_browser), onClick = onOpenBrowser) { RowChevron() }
            ListRow(PoemIcons.Paperclip, stringResource(R.string.file_library_title), onClick = onOpenFiles) { RowChevron() }
            ListRow(PoemIcons.Phone, stringResource(R.string.calls_title), onClick = onOpenCalls) { RowChevron() }
            ListRow(PoemIcons.Chats, stringResource(R.string.wechat_title), onClick = onOpenWechat) {
                WechatEntryStatus(wechatState, wechatBound)
                RowChevron()
            }
            ListRow(PoemIcons.Ripple, stringResource(R.string.proactive_title), onClick = onOpenProactive) { RowChevron() }
            if (personalStart) {
                ListRow(PoemIcons.Message, stringResource(R.string.drawer_personal), onClick = onOpenPersonal) { RowChevron() }
            }
        }

        GroupLabel(stringResource(R.string.settings_preferences))
        GroupCard {
            ListRow(PoemIcons.Moon, stringResource(R.string.settings_during_work), first = true, onClick = onOpenDuringWork) { RowChevron() }
            wakeActive?.let { on ->
                ListRow(PoemIcons.Bell, stringResource(R.string.wake_settings_title), stringResource(R.string.wake_settings_subtitle), onClick = onWakeToggle) {
                    RowValue(stringResource(if (on) R.string.wake_listening else R.string.wake_off)); RowChevron()
                }
            }
            ListRow(PoemIcons.Message, CapsuleSettingsCopy.TITLE, onClick = onOpenCapsule) {
                RowValue(CapsuleSettingsCopy.label(capsuleMode))
                RowChevron()
            }
            ListRow(PoemIcons.Globe, stringResource(R.string.settings_language_appearance), onClick = onOpenLanguage) {
                RowValue(languageLabel(language))
                RowChevron()
            }
            // 人格和语言、外观是一类:定 Poem 怎么表现的全局取值。行尾是现在在用的,主界面上没有别的地方显示它
            onOpenPersonas?.let { open ->
                val personas = (LocalContext.current.applicationContext as? jensen.poem.PoemApp)?.personas
                ListRow(PoemIcons.Chats, stringResource(R.string.persona_title), onClick = open) {
                    if (personas != null) RowValue(personaSummaryValue(personas))
                    RowChevron()
                }
            }
            val (notifText, notifTone) = StatusCopy.notificationSummary(status.notificationOverview().summary)
            ListRow(PoemIcons.Bell, StatusCopy.NOTIFICATIONS, onClick = onOpenNotifications) {
                RowValue(notifText, notifTone)
                RowChevron()
            }
            onPersonalStart?.let { change ->
                val label = stringResource(R.string.settings_personal_start)
                ListRow(PoemIcons.Spark, label) {
                    PoemSwitch(personalStart, change, Modifier.semantics { contentDescription = label })
                }
            }
        }

        GroupLabel(stringResource(R.string.settings_data))
        GroupCard {
            onOpenMemory?.let {
                ListRow(PoemIcons.Heart, stringResource(R.string.memory_and_skills), first = true, onClick = it) { RowChevron() }
            }
            onOpenBackup?.let {
                ListRow(PoemIcons.Archive, stringResource(R.string.backup_title), first = onOpenMemory == null, onClick = it) { RowChevron() }
            }
            ListRow(
                PoemIcons.Archive,
                stringResource(R.string.settings_auto_archive),
                first = onOpenMemory == null && onOpenBackup == null,
                onClick = onOpenAutoArchive,
            ) {
                RowValue(
                    if (autoArchiveDays <= 0) stringResource(R.string.state_off)
                    else pluralStringResource(R.plurals.settings_auto_archive_days, autoArchiveDays, autoArchiveDays),
                )
                RowChevron()
            }
            ListRow(
                PoemIcons.Message,
                stringResource(R.string.recommendations_title),
                onClick = onOpenRecommendations,
            ) { RowChevron() }
            ListRow(PoemIcons.Shield, stringResource(R.string.appaccess_title), onClick = onOpenAppAccess) { RowChevron() }
            ListRow(PoemIcons.Shield, stringResource(R.string.sms_login_title), onClick = onOpenSmsLogin) { RowChevron() }
        }

        GroupLabel(stringResource(R.string.settings_advanced))
        GroupCard {
            ListRow(PoemIcons.Wrench, stringResource(R.string.settings_advanced), first = true, onClick = onOpenAdvanced) { RowChevron() }
        }
        GroupCard {
            ListRow(PoemIcons.Info, stringResource(R.string.settings_about), first = true, onClick = onOpenAbout) {
                TrailingValue(AboutCopy.settingsValue(updateVersion, versionName))
                RowChevron()
            }
        }
    }
}

/** 高级与其他:网络与连接、维护、开发者三组;各能力仍使用原来的完整子页。 */
@Composable
fun AdvancedSettingsContent(
    onBack: () -> Unit,
    proxy: String? = null,
    proxyNote: String? = null,
    onOpenProxy: () -> Unit = {},
    webSearch: WebSearchConfig? = null,
    onOpenWebSearch: () -> Unit = {},
    sandbox: SandboxStatus? = null,
    onOpenSandbox: () -> Unit = {},
    pluginsCount: Int? = null,
    onOpenPlugins: () -> Unit = {},
    onOpenEnvVars: () -> Unit = {},
    showRecovery: Boolean = true,
    onOpenRecovery: () -> Unit = {},
    computerAccess: Boolean? = null,
    onOpenComputerAccess: () -> Unit = {},
    mcpServersCount: Int? = null,
    onOpenMcpServers: () -> Unit = {},
    showRoot: Boolean = false,
    rootCommands: Boolean = false,
    onOpenRoot: () -> Unit = {},
    showDeveloper: Boolean = false,
    onOpenDeveloper: () -> Unit = {},
    onQuit: () -> Unit = {},
) {
    PageScaffold(stringResource(R.string.settings_advanced), onBack) {
        val sandboxRow = sandbox?.takeIf { it !is SandboxStatus.Unsupported }
        if (computerAccess != null || mcpServersCount != null || pluginsCount != null || showRoot) {
            GroupLabel(stringResource(R.string.settings_extensions))
            GroupCard {
                var first = true
                fun take(): Boolean = first.also { first = false }
                computerAccess?.let { on ->
                    ListRow(PoemIcons.Desktop, stringResource(R.string.mcp_title), first = take(), onClick = onOpenComputerAccess) {
                        RowValue(stringResource(if (on) R.string.state_on else R.string.state_off)); RowChevron()
                    }
                }
                mcpServersCount?.let { count ->
                    ListRow(PoemIcons.Link, stringResource(R.string.mcp_servers_title), first = take(), onClick = onOpenMcpServers) {
                        RowValue(stringResource(R.string.mcp_servers_count, count)); RowChevron()
                    }
                }
                pluginsCount?.let {
                    ListRow(PoemIcons.Spark, stringResource(R.string.plugins_title), first = take(), onClick = onOpenPlugins) {
                        RowValue(trPlural(R.plurals.plugins_count, it)); RowChevron()
                    }
                }
                if (showRoot) {
                    ListRow(PoemIcons.Key, PhoneSetupCopy.ROOT_GROUP, PhoneSetupCopy.rootEntryLine(rootCommands), first = take(), onClick = onOpenRoot) {
                        RowChevron()
                    }
                }
            }
        }
        GroupCard {
            ListRow(PoemIcons.Code, stringResource(R.string.env_vars_title), first = true, onClick = onOpenEnvVars) { RowChevron() }
        }
        if (proxy != null || webSearch != null) {
            GroupLabel(stringResource(R.string.settings_network))
            GroupCard {
                var first = true
                fun take(): Boolean = first.also { first = false }
                proxy?.let {
                    ListRow(PoemIcons.Link, NetProxyCopy.TITLE, proxyNote, first = take(), onClick = onOpenProxy) {
                        RowValue(NetProxyCopy.value(it))
                        RowChevron()
                    }
                }
                webSearch?.let { config ->
                    ListRow(PoemIcons.Globe, stringResource(R.string.web_search_title), first = take(), onClick = onOpenWebSearch) {
                        RowValue(WebSearchCopy.value(config)); RowChevron()
                    }
                }
            }
        }
        if (sandboxRow != null) {
            GroupLabel(stringResource(R.string.settings_runtime))
            GroupCard {
                ListRow(PoemIcons.Terminal, stringResource(R.string.settings_sandbox), first = true, onClick = onOpenSandbox) {
                    RowValue(sandboxValue(sandboxRow)); RowChevron()
                }
            }
        }
        if (showRecovery) {
            GroupLabel(stringResource(R.string.settings_maintenance))
            GroupCard {
                ListRow(PoemIcons.Wrench, stringResource(R.string.settings_recovery), first = true, onClick = onOpenRecovery) { RowChevron() }
            }
        }
        if (showDeveloper) {
            GroupLabel(stringResource(R.string.settings_developer_group))
            GroupCard {
                ListRow(PoemIcons.Code, stringResource(R.string.settings_developer), first = true, onClick = onOpenDeveloper) { RowChevron() }
            }
        }

        // 完全退出:和无障碍服务不同,它只是让 Poem 安静下来;下次打开 App 就回来
        GroupCard {
            ListRow(
                PoemIcons.Power, stringResource(R.string.quit_title), stringResource(R.string.quit_row_sub),
                first = true, titleColor = PoemTheme.colors.bad, onClick = onQuit,
            ) { RowChevron() }
        }
    }
}

/** 「手机操作」一行尾部的状态胶囊:无障碍和内置助手都就绪才是「可用」。 */
@Composable
private fun PhoneOpsPill(status: SystemStatus) {
    when {
        status.sdkInt < Prerequisites.MIN_SDK -> StatusPill(stringResource(R.string.pill_unsupported), PillTone.Neutral)
        status.builtinShell == BuiltinShellStatus.Running && status.accessibility == AccessibilityState.On -> StatusPill(stringResource(R.string.pill_available), PillTone.Ok)
        else -> StatusPill(stringResource(R.string.pill_needs_attention), PillTone.Warn)
    }
}

private fun sandboxValue(s: SandboxStatus): String = when (s) {
    is SandboxStatus.Ready -> tr(R.string.sandbox_ready)
    is SandboxStatus.Installing -> tr(R.string.sandbox_preparing)
    is SandboxStatus.Broken -> tr(R.string.pill_needs_attention)
    else -> tr(R.string.sandbox_not_prepared)
}

/**
 * 页面顶上的总状态:一切正常是「一切就绪」;否则变成第一个问题的提示,带修复按钮。
 * 焦点提醒改不了,只在手机操作页的「系统版本」一行里提示,不占这里。
 */
@Composable
private fun StatusSummary(check: Prerequisites.Check, onProblem: (Problem) -> Unit) {
    val problem = check.problems.firstOrNull { it != Problem.FocusMayLeak }
    if (problem == null) {
        StateCard(PoemIcons.Check, stringResource(R.string.all_ready), tone = TileTone.Ok, modifier = Modifier.testTag("settings-status"))
    } else {
        val copy = StatusCopy.banner(problem)
        StateCard(
            PoemIcons.Exclaim, copy.title, copy.detail,
            if (problem in check.blockers) TileTone.Bad else TileTone.Warn,
            Modifier.testTag("settings-status"),
        ) {
            PoemButton(copy.link, { onProblem(problem) }, kind = ButtonKind.Tonal, size = ButtonSize.Small)
        }
    }
}
