package jensen.poem

import android.app.Application
import android.net.Uri
import android.util.Log
import jensen.poem.chat.AndroidBranchWorkspace
import jensen.poem.chat.ConversationDeleter
import jensen.poem.chat.ConversationStore
import jensen.poem.core.cap.sandbox.SandboxStatus
import jensen.poem.R
import jensen.poem.cap.phone.PhoneServices
import jensen.poem.cap.sandbox.AndroidSandbox
import jensen.poem.cap.sandbox.AttachmentLimits
import jensen.poem.cap.sandbox.Attachments
import jensen.poem.cap.sandbox.RuntimePreparer
import jensen.poem.cap.sandbox.SandboxDirs
import jensen.poem.cap.sandbox.SandboxOwner
import jensen.poem.cap.sandbox.SandboxState
import jensen.poem.cap.sandbox.ShareExporter
import jensen.poem.cap.sandbox.SkillsSync
import jensen.poem.cap.sandbox.WorkspaceKey
import jensen.poem.cap.web.SiteRegistry
import jensen.poem.cap.web.WebFiles
import jensen.poem.cap.web.WebOwner
import jensen.poem.cap.web.cdp.WebDevtools
import jensen.poem.capsule.AppForeground
import jensen.poem.capsule.CapsuleController
import jensen.poem.chat.AutoArchive
import jensen.poem.chat.CurrentChat
import jensen.poem.chat.ProjectDeleter
import jensen.poem.chat.ProjectStore
import jensen.poem.chat.SharedDraftStore
import jensen.poem.chat.WorkspaceResolver
import jensen.poem.task.ConfirmationNotifier
import jensen.poem.core.run.Outbox
import jensen.poem.core.run.RunStore
import jensen.poem.core.model.usage.UsageLedger
import jensen.poem.core.workspace.SandboxTree
import jensen.poem.i18n.AppLanguage
import jensen.poem.i18n.ResourceTexts
import jensen.poem.i18n.UiText
import jensen.poem.i18n.tr
import jensen.poem.memory.AppLearningActions
import jensen.poem.memory.MemoryRuntime
import jensen.poem.record.DetailedTraces
import jensen.poem.knowledge.FileRouteStore
import jensen.poem.settings.ApprovalControl
import jensen.poem.settings.ApprovalStore
import jensen.poem.settings.FeatureFlags
import jensen.poem.settings.ProviderStore
import jensen.poem.settings.RecommendedTaskStore
import jensen.poem.settings.proactiveTarget
import jensen.poem.settings.proactiveTargeted
import jensen.poem.settings.ttsModel
import jensen.poem.task.FileChildRunStore
import jensen.poem.task.FileOutboxStore
import jensen.poem.task.FileRunStateStore
import jensen.poem.task.LocalChannel
import jensen.poem.task.RemoteTaskHub
import jensen.poem.task.ResourceScheduler
import jensen.poem.task.RunRecovery
import jensen.poem.task.TaskCenterState
import jensen.poem.task.TaskEnvironment
import jensen.poem.task.TaskRecovery
import jensen.poem.task.TaskService
import jensen.poem.task.TriggerOutcomes
import jensen.poem.task.TriggerRuntime
import jensen.poem.teach.TeachRuntime
import jensen.poem.chat.ui.AttachFiles
import jensen.poem.chat.ui.ChatCopy
import jensen.poem.chat.ui.ChatViewModel
import jensen.poem.chat.ui.TaskActions
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

/**
 * App 容器:进程里共用的服务都在这里建一份,经各自的 Owner 接口交给安卓入口(界面、服务、广播、provider),
 * 其余代码经构造参数拿到。助手进程(HelperMain、ShellService)没有这个对象,不用这里的任何服务。
 */
class PoemApp : Application(), WebOwner, SandboxOwner, TaskEnvironment.Owner, PhoneServices.Owner,
    MemoryRuntime.Owner, ProviderStore.Owner, FileRouteStore.Owner, TaskRecovery.Owner,
    jensen.poem.settings.VoiceSettings.Owner {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    /** 比页面长寿的作用域:页面销毁后仍要跑完的收尾(如通话转写写回)放这里。 */
    val appScope: CoroutineScope get() = scope

    /** 手机能力的服务:内置助手、共用的 shell 连接、配对、「去设置」提示。 */
    override val phone: PhoneServices by lazy { PhoneServices(this) }

    /** 网页标签的 DevTools 会话入口:整个进程一份;连不上时经内置助手代连。 */
    override val webDevtools: WebDevtools by lazy { WebDevtools(phone.hub::openDevtoolsSocket) }

    /** 各任务的标签池共用的标签总数上限。 */
    val resources = ResourceScheduler()
    val detailedTraces by lazy { DetailedTraces(this) }

    val remoteTasks by lazy { RemoteTaskHub(this) }
    internal fun workflowInterrupted(attemptId: String) {
        scope.launch(Dispatchers.IO) { workflows.complete(attemptId, false, "", "interrupted") }
    }
    val workflows by lazy {
        jensen.poem.workflow.WorkflowRuntime(
            jensen.poem.workflow.WorkflowStore(
                java.io.File(filesDir, jensen.poem.workflow.WorkflowStore.FILE),
                jensen.poem.settings.KeystoreKeyCipher("poem-workflows"),
            ),
        ) { dispatch -> TaskService.startWorkflow(this, dispatch.attemptId) }
    }


    /** 通话功能：设置页负责开关与凭证；CallRuntime 是本地状态与实时语音的宿主，AndroidPhoneCallPort 是交给模型的工具入口。 */
    private val callRuntime = lazy { jensen.poem.calls.CallRuntime(this) }
    val calls by callRuntime
    internal val runningCalls get() = if (callRuntime.isInitialized()) calls else null
    val callPort by lazy { jensen.poem.calls.AndroidPhoneCallPort(calls) }

    /** Web 控制台读的对话与运行中任务;只读,不参与任务执行。 */
    val remoteCompanion by lazy {
        jensen.poem.chat.RemoteConversationReader(conversations) { taskState.runs.value }
    }

    val deviceAccess by lazy { jensen.poem.device.AndroidDeviceAccess(this) { phone.hub.shell.value } }
    /** 插件市场设置(地址、回报安装、预发布)。默认未配置。 */
    val marketSettings by lazy { jensen.poem.settings.MarketSettings(jensen.poem.identity.PoemIdentity.preferences(this, "plugin-market")) }

    /** 按当前设置创建市场客户端;地址未配置时返回 null。每次调用都读最新设置。 */
    fun marketRepository(): jensen.poem.plugin.market.MarketRepository? {
        val config = marketSettings.get().config()
        if (!config.enabled) return null
        return jensen.poem.plugin.market.MarketRepository.create(this, config) {
            // 账号令牌来自已配对的中继账号；仓库只会把它发给与账号服务器同源的市场
            computers.relayAccountOrNull()?.let { it.server to it.token }
        }
    }

    /** 电脑一侧(Happy Protocol V2):已配对的电脑、手机/电脑切换、各电脑会话。凭据用密钥库加密存。 */
    val computers: jensen.poem.computer.ComputerHub by lazy {
        val prefs = jensen.poem.identity.PoemIdentity.preferences(this, "computers")
        jensen.poem.computer.ComputerHub(
            jensen.poem.computer.ComputerStore(prefs, jensen.poem.settings.KeystoreKeyCipher("poem-computers"), java.io.File(noBackupFilesDir, "relay-cache")),
            scope,
            jensen.poem.computer.SideStore(jensen.poem.identity.PoemIdentity.preferences(this, "computer-side")),
            modelsStore = jensen.poem.computer.ComputerModelsStore.of(jensen.poem.identity.PoemIdentity.preferences(this, "computer-models"), jensen.poem.settings.KeystoreKeyCipher("poem-computer-models")),
        ).also { it.notifier = jensen.poem.computer.ComputerNeedsYouNotifier(this) }
    }

    /**
     * 电脑连接(MCP):开关、访问令牌(和服务商的 Key 一样加密存)、监听。局域网那种默认关着;
     * USB 那种由电脑经 adb 打开,只到这次关机为止(开机编号和 shell 里 `settings get global boot_count` 读到的一样)。
     */
    val mcp by lazy {
        val settingsDir = java.io.File(filesDir, "settings")
        val settings = jensen.poem.settings.McpSettings(settingsDir, jensen.poem.settings.KeystoreKeyCipher("poem-mcp-token"))
        val history = jensen.poem.task.PhoneHistory(conversations, jensen.poem.record.RunStore(this), detailedTraces.store,
            allowed = { settings.historyEnabled.value }, live = { remoteTasks.list(100) })
        jensen.poem.mcp.McpRuntime(this, settings,
            jensen.poem.settings.McpUsbSettings(settingsDir,
                bootId = { android.provider.Settings.Global.getString(contentResolver, android.provider.Settings.Global.BOOT_COUNT) ?: "null" },
                infoFile = { getExternalFilesDir(null)?.let { java.io.File(it, jensen.poem.core.mcp.McpUsb.INFO_FILE) } },
                migrateTaskOwner = remoteTasks::migrateUsbOwner),
            remoteTasks, deviceAccess,
            jensen.poem.settings.RelaySettings(settingsDir, jensen.poem.settings.KeystoreKeyCipher("poem-remote-relay")),
            history, callPort, remoteCompanion)
    }
    val childRuns by lazy { FileChildRunStore(java.io.File(filesDir, "children-v3.json")) }
    val followUpQueue: jensen.poem.task.FollowUpQueue by lazy {
        jensen.poem.task.FollowUpQueue(jensen.poem.task.FileFollowUpQueueStore(java.io.File(filesDir, "followups-v1.json")))
    }

    /** 外部 MCP server 的设置(与「连接电脑」的 inbound 设置分开)。 */
    val mcpServers by lazy {
        jensen.poem.settings.McpServerStore(
            java.io.File(filesDir, "settings"),
            jensen.poem.settings.KeystoreKeyCipher("poem-mcp-servers"),
            stdio = jensen.poem.core.cap.mcp.McpStdioLauncher { workspace, argv, environment ->
                val process = AndroidSandbox(this, SandboxState.get(this)).openProcess(workspace, argv, null, environment)
                object : jensen.poem.core.cap.mcp.McpStdioProcess {
                    override val stdin get() = process.stdin
                    override val stdout get() = process.stdout
                    override val stderr get() = process.stderr
                    override fun close() = process.close()
                }
            },
            catalog = jensen.poem.settings.McpCatalogAssets.load(this),
            packageProvisioner = jensen.poem.mcp.McpPackageManager(AndroidSandbox(this, SandboxState.get(this))),
        )
    }
    /** 已安装的插件:zip 安装、启停与只读技能;任务开始时给技能目录一份固定快照。 */
    val plugins by lazy {
        jensen.poem.plugin.PluginRegistry(filesDir, scope,
            log = { msg, e -> Log.w("PoemPlugin", msg, e) })
    }

    /** 人格:命名的自定义提示词层,存在 settings 目录;不加密,不含密钥。 */
    val personas by lazy { jensen.poem.settings.PersonaStore(java.io.File(filesDir, "settings")) }
    override val tabBudget get() = resources.tabBudget

    /** 任务结束后留在后台接着运行的那一页;关掉时在来源对话那一轮记下原因(对话页那一轮下面显示「后台网页已关闭」)。 */
    override val pageKeeper: jensen.poem.cap.web.PageKeeper by lazy {
        jensen.poem.cap.web.PageKeeper(this, tabBudget).also { k ->
            k.onClosed = { p, reason ->
                p.runId?.let { runId ->
                    scope.launch(Dispatchers.IO) {
                        runCatching { conversations.updateTurn(p.conversationId, runId) { it.copy(keptPageClosed = reason.wire) } }
                            .onFailure { android.util.Log.w("PoemApp", "could not note the kept page closing", it) }
                    }
                }
            }
        }
    }

    /** 记忆、个人技能、开关与结果卡片提示。 */
    override val memory: MemoryRuntime by lazy { MemoryRuntime(this) }

    /** 本机的 token 用量账本:经模型配置建出的每个模型的每次调用都记在这里。 */
    val usage: UsageLedger by lazy { UsageLedger(java.io.File(filesDir, "usage-v1.json")) }

    /** 模型配置与 Key;建出的模型都套上计量,记到 [usage]。 */
    override val providers: ProviderStore by lazy {
        ProviderStore.create(this, usage, "Poem/${BuildConfig.VERSION_NAME}", usage::providerTokensToday,
            proactiveUsage = usage::proactiveTokensToday, proactiveLimit = { FeatureFlags.get(this).proactiveDailyTokenBudget() },
            proactiveCalls = usage::proactiveCallsToday).also { store ->
            voiceSettings.reconcileTtsChoice(store)
            scope.launch(Dispatchers.Main.immediate) {
                store.providers.collect { voiceSettings.reconcileTtsChoice(store) }
            }
        }
    }

    /** 首页可编辑的推荐任务列表,聊天页与设置页共用同一个持久化实例。 */
    val recommendedTasks: RecommendedTaskStore by lazy { RecommendedTaskStore(java.io.File(filesDir, "recommended-tasks-v1.json")) }

    /** 微信通道的凭证、消息游标和运行时均由应用进程共享。 */
    val wechatStore: jensen.poem.wechat.WechatStore by lazy {
        jensen.poem.wechat.WechatStore(java.io.File(filesDir, "wechat"), jensen.poem.settings.KeystoreKeyCipher("poem-wechat"))
    }
    val wechat: jensen.poem.wechat.WechatRuntime by lazy { jensen.poem.wechat.WechatRuntime(this, wechatStore) }

    /** 更新包下载器与自动下载观察器由 UI 和后台任务共用。 */
    val apkUpdater: jensen.poem.about.ApkUpdater by lazy { jensen.poem.about.ApkUpdater(this, mirrorSettings = updateMirrors::snapshot) }
    internal val automaticUpdates: jensen.poem.about.AutomaticUpdates by lazy {
        jensen.poem.about.AutomaticUpdates(this, apkUpdater).also { watcher ->
            scope.launch { watcher.watch(updates.state) }
        }
    }

    /** 语音转文字的选择:整个进程一份,设置页改了输入框立刻看得到(两份实例互相看不到对方的 set)。 */
    val speech: jensen.poem.voice.SpeechSettings by lazy { jensen.poem.voice.SpeechSettings.get(this) }

    /** 语音输入的入口,输入框和悬浮胶囊共用。 */
    val voice: jensen.poem.voice.VoiceInput by lazy { jensen.poem.voice.VoiceInput(this, speech, providers) }

    /** 用 ChatGPT 登录:跑在 App 的作用域里,期间开前台服务撑住进程(见 [jensen.poem.settings.ChatGptSignIns])。 */
    val chatGptSignIn by lazy {
        jensen.poem.settings.ChatGptSignIns(scope,
            keepAlive = { jensen.poem.settings.ChatGptSignInService.start(this) },
            log = { msg, e -> Log.w("PoemChatGpt", msg, e) })
    }

    /** 经验路线。 */
    override val routes: FileRouteStore by lazy { FileRouteStore.create(this) }

    /** 异常退出后留下的系统改动的恢复;在跑的任务登记在这里。 */
    override val taskRecovery: TaskRecovery by lazy { TaskRecovery(this, phone.sharedShell) }

    /** 运行账本与送达账本:整个进程一份,任务服务和启动时的恢复共用(同一个文件不能有两份实例)。 */
    val runStore: RunStore by lazy { FileRunStateStore(java.io.File(filesDir, "runs-v3.json")) }
    val outbox: Outbox by lazy { Outbox(FileOutboxStore(java.io.File(filesDir, "outbox-v3.json"))) }

    /** 没结束的运行的善后(标中断、补送、告知):进程里只做一次,App 启动和任务服务启动都调它。 */
    val runRecovery: RunRecovery by lazy {
        val app = this
        val local = LocalChannel { _, delivery ->
            TaskService.ensureChannels(app)
            TaskService.notifyDelivery(app, delivery, TaskService.nextResultId())
        }
        RunRecovery(runStore, outbox, { id -> if (id == LocalChannel.ID) local else wechat.channelFor(id) }, object : TriggerOutcomes {
            override fun interrupted(key: String, reason: String) = TriggerRuntime.interrupted(app, key, reason)
            override fun delivered(key: String) = TriggerRuntime.delivered(app, key)
            override fun actionFailed(key: String, reason: String) = TriggerRuntime.actionFailed(app, key, reason)
        }, conversations, scope, records = jensen.poem.record.RunStore(app).reader(), label = jensen.poem.ui.ToolLabels(jensen.poem.core.assembly.knownTools())::label,
            appLabel = { jensen.poem.task.ConfirmationNotifier.appLabel(app, it) },
            languageTag = { jensen.poem.i18n.AppLanguage.resolved(app).tag },
            scheduledLocalChannel = LocalChannel { _, delivery ->
                TaskService.ensureChannels(app)
                TaskService.notifyDelivery(app, delivery, TaskService.nextResultId(), true)
            })
    }

    /** 站点登记表(登录过的网站等):设置页和标签池共用。 */
    override val webSites: SiteRegistry by lazy { SiteRegistry(java.io.File(filesDir, "web")) }

    /** `files/sandbox/` 的树锁:安装、重置、命令、下载、附件都在它的许可里写。 */
    override val sandboxTree = SandboxTree()

    /** 任务从 App 拿的模型来源、评测钩子、屏幕画面的开关。 */
    override val tasks = TaskEnvironment()

    /** 沙箱状态:安装服务更新的,设置页与 Agent 看到的是同一份。 */
    override val sandboxState: SandboxState by lazy { SandboxState(this) }

    /** 对话记录:整个进程一份,任务服务、聊天界面、结果卡片的按钮共用。 */
    val conversations: ConversationStore by lazy { ConversationStore(this) }

    /** 项目定义:整个进程一份。 */
    val projects: ProjectStore by lazy { ProjectStore(this) }

    /** 对话编号到工作区的解析器(不依赖 [chat] 避免循环 lazy)。 */
    val workspaceResolver: WorkspaceResolver by lazy { WorkspaceResolver(conversations, projects) }

    /** 系统分享尚未发送的草稿和它的私有附件副本。 */
    val sharedDrafts: SharedDraftStore by lazy { SharedDraftStore(java.io.File(filesDir, "shared-drafts")) }

    /** 用户自己打开的终端(按工作区):只从界面进,不交给任何任务,也不写运行记录。 */
    val terminals: jensen.poem.terminal.TerminalHub by lazy {
        jensen.poem.terminal.TerminalHub(this, conversations, projects)
    }

    /** 删项目:停掉旗下对话的当前任务、删除项目内对话与项目定义,并清掉共享工作区 `p-<id>`。 */
    val projectDeleter: ProjectDeleter by lazy {
        val app = this
        ProjectDeleter(
            projects, conversations, taskState.activeConversations,
            cancelTasks = { id -> taskState.runs.value.filter { it.conversationId == id }.forEach { TaskService.cancel(app, it.key) } },
            schedulesOf = { id -> TriggerRuntime.list(app).filter { it.threadId == id }.map { it.id } },
            deleteProjectWorkspace = { pid -> SandboxDirs(app).deleteWorkspace(WorkspaceKey.Project(pid)) },
            forgetRemoteTasks = { id ->
                if (jensen.poem.core.remote.RemoteTaskService.isConversation(id)) remoteTasks.forget(id)
            },
            onDeleted = { pid, ids ->
                val imports = jensen.poem.task.DeviceImportStore.get(app)
                imports.removeWorkspace(WorkspaceKey.Project(pid).wire)
                ids.forEach(imports::removeConversation)
            },
        )
    }

    /** 删对话(侧栏长按):停掉它的当前任务并删工作区(同项目对话保留共享工作区),保留定时任务。 */
    val conversationDeleter: ConversationDeleter by lazy {
        val app = this
        ConversationDeleter(
            conversations, taskState.activeConversations,
            forgetRemoteTasks = { id ->
                if (jensen.poem.core.remote.RemoteTaskService.isConversation(id)) remoteTasks.forget(id)
            },
            cancelTasks = { id -> taskState.runs.value.filter { it.conversationId == id }.forEach { TaskService.cancel(app, it.key) } },
            schedulesOf = { id -> TriggerRuntime.list(app).filter { it.threadId == id }.map { it.id } },
            deleteWorkspace = { id ->
                // 工作区里有附件、用户发来的屏幕、任务写的文件;沙箱里的命令碰得到这里,和命令、导入、重置互斥着删
                try { SandboxDirs(app).deleteWorkspace(WorkspaceKey.Conversation(id)) }
                finally { jensen.poem.task.DeviceImportStore.get(app).removeConversation(id) }
            },
            isSharedWorkspace = { id -> workspaceResolver.isShared(id) },
            onDeleted = { id -> jensen.poem.task.DeviceImportStore.get(app).removeConversation(id) },
        )
    }

    /** 用户发来的屏幕(跟着各自的对话存在工作区里)。 */
    val userScreens: jensen.poem.chat.UserScreenFiles by lazy { jensen.poem.chat.UserScreenFiles(this) }

    /** 全局的询问 / 自主:整个进程一份,设置页和各任务共用。 */
    val approvals: ApprovalStore by lazy { ApprovalStore(java.io.File(filesDir, "approvals.json")) }

    val appAccess: jensen.poem.settings.AppAccessStore by lazy {
        jensen.poem.settings.AppAccessStore(java.io.File(filesDir, "app-access.json"))
    }

    val proactive by lazy {
        jensen.poem.proactive.ProactiveRuntime.create(this,
            { jensen.poem.proactive.AppGate.of(appAccess.current()) },
            appAccess.state.map { jensen.poem.proactive.AppGate.of(it) }.distinctUntilChanged(),
            jensen.poem.proactive.TriageHooks(
                target = { providers.proactiveTarget() }, model = { call -> providers.proactiveTargeted(call) },
                tokensToday = { usage.proactiveTokensToday() }, callsToday = { usage.proactiveCallsToday() },
                usageVersion = { usage.version }, busy = taskState.busy,
            ),
        ) { phone.shellManager.commandRunner }
    }

    val selfUi = jensen.poem.self.SelfUi()

    val savedChecklists by lazy {
        jensen.poem.chat.SavedChecklistStore(
            java.io.File(filesDir, jensen.poem.chat.SavedChecklistStore.FILE),
            jensen.poem.settings.KeystoreKeyCipher("poem-saved-checklists"),
        )
    }

    /** 全局的询问 / 自主和各任务自己的那一份;开发者选项里的「自主模式」经它改。 */
    val approvalControl: ApprovalControl by lazy { ApprovalControl(approvals) }

    /** 各 Run 的队列与展示状态跟 App 进程走，Service 重建时继续使用同一份。 */
    val taskState = TaskCenterState()

    /** 长期个人主会话与其独立任务，由进程持有。 */
    val personal by lazy { jensen.poem.personal.PersonalRuntime(this) }

    /** Poem 自己的界面此刻看不看得见。 */
    val foreground = AppForeground()

    /** 更新镜像:用户可增删改排序;下载按它走。 */
    val updateMirrors: jensen.poem.about.UpdateMirrorStore by lazy {
        jensen.poem.about.UpdateMirrorStore(java.io.File(filesDir, jensen.poem.about.UpdateMirrorStore.FILE))
    }

    /** 检查更新:查到的新版本跟进程走,侧栏、设置首页、关于页的红点看同一份。 */
    val updates: jensen.poem.about.UpdateChecker by lazy {
        jensen.poem.about.UpdateChecker(java.io.File(filesDir, "update-v1.json"), BuildConfig.VERSION_NAME,
            releaseApi = jensen.poem.about.PoemLinks.RELEASES_API.orEmpty(),
            deviceAbis = android.os.Build.SUPPORTED_ABIS.toList(), currentVersionCode = BuildConfig.VERSION_CODE.toLong())
    }

    /** 浮在别的 App 上的悬浮胶囊。 */
    val capsule: CapsuleController by lazy { CapsuleController(this, taskState, foreground, resources.takeoverQueue) }

    /** Poem 自己的朗读播放器:全进程一个,聊天里的「朗读」和设置页的测试共用。 */
    val voicePlayer by lazy { jensen.poem.voice.VoicePlayer(this) }
    override val voiceSettings by lazy {
        jensen.poem.settings.VoiceSettings(getSharedPreferences(FeatureFlags.PREFS, MODE_PRIVATE))
    }

    /** 播放工作区里的一段音频(生成结果);读不到时什么都不做。 */
    private suspend fun playWorkspaceAudio(conversationId: String, path: String) {
        val prefix = jensen.poem.core.workspace.SandboxPaths.WORKSPACE + "/"
        if (!path.startsWith(prefix)) return
        val rel = path.removePrefix(prefix)
        if (rel.isEmpty() || rel.split('/').any { it.isEmpty() || it == "." || it == ".." }) return
        val dirs = jensen.poem.cap.sandbox.SandboxDirs(this)
        val key = workspaceResolver.resolve(conversationId)
        val bytes = dirs.tree.shared {
            dirs.gate.openRead(dirs.workspace(key), rel).use { g ->
                if (g.size > 20L * 1024 * 1024) null else g.read(0, g.size.toInt())
            }
        } ?: return
        val mime = android.webkit.MimeTypeMap.getSingleton()
            .getMimeTypeFromExtension(path.substringAfterLast('.', "").lowercase())
            ?.takeIf { it.startsWith("audio/") } ?: "audio/wav"
        voicePlayer.play(bytes, mime)
    }

    /** 合成一句话并在本机播放;关闭或未配置时跳过,失败交给聊天页显示。 */
    internal suspend fun speak(
        text: String,
        synthesize: suspend (String) -> Unit = { words ->
            val voiceModels = jensen.poem.voice.model.VoiceModelEnvironment.get(this)
            if (voiceModels.tts.migrated) {
                jensen.poem.media.readAloudMigrated(
                    words,
                    voiceSettings,
                    this,
                    voiceModels.tts,
                    play = { model, requests, streaming -> voicePlayer.playRequests(model, requests, streaming) },
                )
            } else {
                jensen.poem.media.readAloud(
                    words,
                    voiceSettings,
                    model = { choice, caps -> ProviderStore.get(this).ttsModel(choice, caps) },
                    play = { model, requests, streaming -> voicePlayer.playRequests(model, requests, streaming) },
                )
            }
        },
    ) = synthesize(text)

    /** 人工示范。onCreate 里建好；在那之前的无障碍事件不采集。 */
    lateinit var teach: TeachRuntime
        private set
    val teachReady: Boolean get() = ::teach.isInitialized

    /** 对话页的状态跟进程走:界面关了再打开,正在跑的任务的步骤还在。 */
    val chat: ChatViewModel by lazy {
        val app = this
        ChatViewModel(
            CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate),
            taskState.state,
            taskState.takeoverStage,
            object : TaskActions {
                override fun start(goal: String, conversationId: String) = TaskService.start(app, goal, conversationId)
                override fun steer(conversationId: String, messageId: String, text: String) = TaskService.start(app, text, conversationId, messageId)
                override fun enqueueFollowUp(conversationId: String, messageId: String, text: String, startIfIdle: Boolean) =
                    TaskService.enqueueFollowUp(app, conversationId, messageId, text, startIfIdle = startIfIdle)
                override fun cancelFollowUp(conversationId: String, messageId: String): Boolean = app.followUpQueue.cancel(messageId) != null
                override fun drainFollowUps(conversationId: String) = TaskService.drainFollowUps(app, conversationId)
                override fun withdrawSteer(conversationId: String, messageId: String) = taskState.run(conversationId)?.withdrawSteer(messageId) ?: false
                override fun cancel() = TaskService.cancel(app)
                override fun resume() = TaskService.resume(app)
                override fun takeOver() = TaskService.takeOver(app)
                override fun handBack() = TaskService.handBack(app)
                override fun finishedMyself() = TaskService.finishedMyself(app)
                override fun skip() = TaskService.skip(app)
                override fun answer(text: String) = TaskService.answer(app, text)
                override fun approve(key: Int) = TaskService.approve(app, key)
                override fun decline(key: Int) = TaskService.decline(app, key)
                override fun show(conversationId: String) = taskState.show(conversationId)

                // 按下那一刻就换成该对话任务的编号:之后切了对话、或那个任务换了,动作也不会落到别的任务上
                private fun key(conversationId: String) = taskState.run(conversationId)?.key
                override fun cancelIn(conversationId: String) { key(conversationId)?.let { TaskService.cancel(app, it) } }
                override fun resumeIn(conversationId: String) { key(conversationId)?.let { TaskService.resume(app, it) } }
                override fun takeOverIn(conversationId: String) { key(conversationId)?.let { TaskService.takeOver(app, runKey = it) } }
                override fun handBackIn(conversationId: String) { key(conversationId)?.let { TaskService.handBack(app, runKey = it) } }
                override fun finishedMyselfIn(conversationId: String) { key(conversationId)?.let { TaskService.finishedMyself(app, runKey = it) } }
                override fun skipIn(conversationId: String) { key(conversationId)?.let { TaskService.skip(app, runKey = it) } }
                override fun answerIn(conversationId: String, text: String) { key(conversationId)?.let { TaskService.answer(app, text, it) } }
                override fun approveIn(conversationId: String, key: Int) { key(conversationId)?.let { TaskService.approve(app, key, it) } }
                override fun declineIn(conversationId: String, key: Int) { key(conversationId)?.let { TaskService.decline(app, key, it) } }
                override fun togglePipSoundIn(conversationId: String) { taskState.run(conversationId)?.togglePipSound() }
            },
            conversations,
            serviceBusy = taskState.busy,
            followUps = followUpQueue.changes,
            appLabel = { ConfirmationNotifier.appLabel(app, it) },
            // 虚拟屏上打开过 App,或在用内置浏览器:画中画才有画面可看(只建了空屏的不算)
            screenOpen = tasks.previewOpen
                .stateIn(scope, SharingStarted.Eagerly, tasks.agentAppShown.value || tasks.webScreenOpen.value),
            endedRunId = taskState.endedRunId,
            // 按对话取它自己的任务,不用服务对外那一份(并行时那是显示中的别的任务)
            liveRunId = { taskState.run(it)?.runId?.value },
            endedRunIds = taskState.endedRunIds,
            parallelFlag = { FeatureFlags.get(app).speedFlags().parallelTasks },
            shownTask = taskState.shownTask,
            activeConversations = taskState.activeConversations,
            runGoal = { taskState.run(it)?.goal },
            runState = { taskState.run(it)?.state },
            runNotes = memory.notes,
            learning = AppLearningActions(app, memory),
            memoryItems = memory.items(),
            // 附件进对话的工作区,不需要运行环境已准备好:设备支持就给附件按钮
            sandboxReady = SandboxState.get(app).status.map { it !is SandboxStatus.Unsupported }
                .stateIn(scope, SharingStarted.Eagerly, SandboxState.get(app).status.value !is SandboxStatus.Unsupported),
            sharedFiles = taskState.sharedFiles,
            generatedAudios = taskState.audios,
            playAudio = { id, path -> playWorkspaceAudio(id, path) },
            generatedPhotos = taskState.photos,
            activities = taskState.activities,
            steers = taskState.steers,
            summarizing = taskState.summarizing,
            importAttachments = { id, uris ->
                val sandbox = AndroidSandbox(app, SandboxState.get(app))
                val dirs = SandboxDirs(app)
                val key = workspaceResolver.resolve(id)
                val flags = FeatureFlags.get(app)
                Attachments.importInto(app, uris.map(Uri::parse), dirs.workspace(key), dirs.gate, dirs.tree,
                    freeBytes = sandbox::freeBytes, workspaceBytes = { sandbox.workspaceBytes(key) },
                    limits = AttachmentLimits(flags.attachmentMaxBytes(), flags.workspaceMaxBytes()))
            },
            describeAttachments = { uris -> AttachFiles.describe(app, uris) },
            deletionImpact = conversationDeleter::impact,
            removeConversation = { id -> followUpQueue.dropConversation(id); conversationDeleter.delete(id) },
            keptPage = pageKeeper.page,
            closeKept = { pageKeeper.close(jensen.poem.core.cap.web.KeptPageClose.User) },
            branchWorkspace = AndroidBranchWorkspace(app),
            // 标题后面加当前界面语言的「分支」后缀;源标题太长时先截短,后缀留着
            branchTitle = { base -> ChatCopy.branchTitle(base, tr(R.string.chat_branch_title_suffix)) },
            sharedDrafts = sharedDrafts,
            sharedDraftUri = { attachment ->
                sharedDrafts.attachmentFile(attachment.fileName)?.let { file ->
                    androidx.core.content.FileProvider.getUriForFile(
                        app, jensen.poem.chat.AttachFilesProvider.authority(app.packageName), file, attachment.name,
                    ).toString()
                }.orEmpty()
            },
            teaching = { teachReady && teach.blocksTasks() },
            onTeachingBlocked = { android.widget.Toast.makeText(app, tr(R.string.teach_blocked_task), android.widget.Toast.LENGTH_LONG).show() },
            voiceReady = voiceSettings.state.map { it.enabled && it.choice != null }
                .stateIn(scope, SharingStarted.Eagerly, voiceSettings.state.value.enabled && voiceSettings.state.value.choice != null),
            autoRead = voiceSettings.state.map { it.enabled && it.autoRead }
                .stateIn(scope, SharingStarted.Eagerly, voiceSettings.state.value.let { it.enabled && it.autoRead }),
            voicePlayback = voicePlayer.state,
            speakText = { text -> speak(text) },
            stopVoice = { voicePlayer.stop() },
            voiceFailed = voicePlayer::fail,
            projectStore = projects,
            projectDeletionImpact = projectDeleter::impact,
            removeProject = { pid ->
                projectDeleter.memberConversationIds(pid).forEach(followUpQueue::dropConversation)
                projectDeleter.delete(pid)
            },
            workspaceResolver = workspaceResolver,
        )
    }

    override fun onCreate() {
        super.onCreate()
        // One-time legacy voice migration before any migrated consumer is initialized; a failure retains legacy behavior.
        runCatching { migrateLegacyVoice() }
        // 上次进程在复制或绑定分享草稿途中退出时留下的临时文件;目录至多保留一份有效草稿。
        runCatching { sharedDrafts.cleanup() }
        scope.launch(Dispatchers.IO) {
            runCatching { updateMirrors.ensureLoaded() }
            runCatching { jensen.poem.task.AndroidDeviceFiles.cleanupStaging(SandboxDirs(this@PoemApp)) }
                .onFailure { Log.w("PoemImport", "Could not clean device import staging", it) }
        }
        // 界面以外的文字(通知、服务、悬浮胶囊)按 App 语言取
        AppLanguage.applyDefaultLocale(this)
        UiText.source = ResourceTexts { AppLanguage.resources(this) }
        teach = jensen.poem.teach.TeachRuntime(this, taskState)
        teach.recover()
        registerActivityLifecycleCallbacks(foreground)
        val flags = FeatureFlags.get(this)
        // 用户点了「完全退出」:进程可能被无障碍服务重新拉起。胶囊照样接线(开关按退出算关着,见 CapsuleController),
        // 但运行环境准备和没结束的运行的善后先不做,免得刚退出就冒出一条通知;用户下次打开 Poem 时补上(见 [resumeAfterQuit])。
        val quit = flags.quitRequested()
        // 设置 › 网络代理:Poem 自己的连接从第一个请求起就按它走;SOCKS 代理的账号密码经全进程的认证器给
        jensen.poem.settings.NetProxyStore.get(this)
        jensen.poem.core.net.NetProxy.shared.installSocksAuth()
        // 内置浏览器:设了代理才给 WebView 设上(读设置要解密,放到后台;没设代理不为此加载 WebView)
        scope.launch(Dispatchers.IO) { runCatching { jensen.poem.cap.web.WebProxy.apply(this@PoemApp) } }
        capsule.start()
        // 内置助手的真实现,并开始看着助手(Poem 进程起来后,还活着的助手会自己交接 Binder)
        phone.shellManager.start()
        // 连接一可用就补上默认打开的几项能力
        phone.recovery.start()
        // 告诉内置助手:Poem 被杀后要不要把它拉起来(胶囊一直显示或有任务在跑时才要;退出期间都不要)
        jensen.poem.cap.phone.setup.RestoreWishSync(
            phone.hub, flags.capsuleModeChanges(), taskState.busy, phone.recoverySettings.consent,
            phone.recovery.accessibility, flags.quitChanges(),
        ).start()
        // 上次异常退出时留下的改动(App 被静音)在这里恢复
        scope.launch { taskRecovery.recover() }
        // 上次进程被杀时没结束的运行:现在就标为中断并告知,不等任务服务起来
        if (!quit) runRecovery.recover().let { if (it.isNotEmpty()) Log.w("PoemTask", "${it.size} runs interrupted by process restart") }
        // 用户已绑定并打开微信渠道时恢复监听；完全退出期间由各运行入口统一拒绝补起
        wechat.ensureRunning()
        if (flags.proactive()) proactive.start(paused = quit)
        // 先对一下设备时区;退出期间不排闹钟,重新打开时再补排
        if (!quit) scope.launch(Dispatchers.IO) { runCatching { TriggerRuntime.syncTimeZone(this@PoemApp); TriggerRuntime.rearm(this@PoemApp) } }
        // 自动归档:太久没新消息的对话收进归档(设置里开着才跑);退出期间等下次打开再补
        if (!quit) autoArchiveNow()
        // 给电脑跑的「经 USB 连接」脚本;顺带清掉上次开机留下的 USB 连接信息
        scope.launch(Dispatchers.IO) { runCatching { mcp.writeUsbScript() }.onFailure { Log.w("PoemMcp", "cannot write USB script", it) } }
        // 上次导出写到一半被杀留下的空壳条目
        scope.launch { runCatching { ShareExporter(this@PoemApp).cleanPending() } }
        // 上次存音乐库写到一半被杀留下的空壳条目
        scope.launch { runCatching { jensen.poem.cap.audio.AudioExporter(this@PoemApp).cleanPending() } }
        scope.launch { runCatching { jensen.poem.media.AudioShareExporter(this@PoemApp).cleanPending() } }
        // 上次存相册写到一半被杀留下的空壳条目
        scope.launch { runCatching { jensen.poem.cap.image.ImageExporter(this@PoemApp).cleanPending() } }
        scope.launch { runCatching { jensen.poem.media.VideoExporter(this@PoemApp).cleanPending() } }
        // 上次分享图片复制到一半被杀留下的空壳条目
        scope.launch { runCatching { jensen.poem.media.ShareFileExporter(this@PoemApp).cleanPending() } }
        // 上次进程留下的网页上传副本
        scope.launch { runCatching { WebFiles.clearStale(this@PoemApp, SandboxDirs(this@PoemApp).gate) } }
        // 更新已经装上后,关于页下好的安装包
        scope.launch(Dispatchers.IO) { runCatching { apkUpdater.dropInstalled() } }
        // 运行环境没准备好(首次启动、Poem 升级后)就在后台准备,不联网、对用户不可见
        if (!quit) RuntimePreparer.ensure(this)
        // 沙箱就绪(启动时已就绪,或刚装好)就把技能目录核对一次:App 更新带来的脚本马上能用
        scope.launch {
            SandboxState.get(this@PoemApp).status.first { it is SandboxStatus.Ready }
            val state = SandboxState.get(this@PoemApp)
            runCatching { SkillsSync.sync(SandboxDirs(this@PoemApp)) { state.status.value is SandboxStatus.Ready } }
        }
    }


    fun autoArchiveNow() {
        val days = FeatureFlags.get(this).autoArchiveDays()
        if (days <= 0) return
        scope.launch(Dispatchers.IO) {
            runCatching {
                jensen.poem.chat.AutoArchive.run(
                    conversations, days, running = taskState.activeConversations.value,
                    currentId = (conversations.currentChat() as? jensen.poem.chat.CurrentChat.Open)?.id,
                    isRunning = { it in taskState.activeConversations.value },
                )
            }.onFailure { Log.w("PoemChat", "could not auto archive conversations", it) }
        }
    }

    /** One-time legacy voice migration; builds the read-only snapshot without initializing [calls]. */
    private fun migrateLegacyVoice() {
        val environment = jensen.poem.voice.model.VoiceModelEnvironment.get(this)
        val source = jensen.poem.voice.model.LegacyVoiceSnapshotSource {
            val profileStore = jensen.poem.calls.CallVoiceProfileStore.create(this)
            val activeProfileId = jensen.poem.calls.CallSettings.create(this).state.value.activeVoiceProfileId
            jensen.poem.voice.model.LegacyVoiceSnapshot(
                speech = speech.legacySnapshot(),
                tts = voiceSettings.legacySnapshot(),
                realtime = profileStore.legacySnapshot(activeProfileId),
            )
        }
        environment.migrateLegacy(source)
    }

    /** 用户重新打开 Poem:补上退出时略过的启动工作(见 [jensen.poem.PoemQuit])。 */
    fun resumeAfterQuit() {
        runRecovery.recover()
        RuntimePreparer.ensure(this)
        autoArchiveNow()
        mcp.ensureRunning()
        wechat.ensureRunning()
        if (FeatureFlags.get(this).proactive()) proactive.start(paused = false)
        scope.launch(Dispatchers.IO) {
            runCatching { TriggerRuntime.syncTimeZone(this@PoemApp); TriggerRuntime.rearm(this@PoemApp) }
                .onFailure { Log.w("PoemTrigger", "could not restore schedules after quit", it) }
        }
    }
}
