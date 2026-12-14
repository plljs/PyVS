"""日志文案迁移：按原文精确匹配，一条一条替换为 "{}", t("cli.log.xxx")，并写出翻译片段 fragments/L1.json。
每条要求原文在对应文件里恰好出现 expect 次，否则中止（不做模糊匹配）。
"""
import json, sys
LF = chr(10)
CRLF = chr(13) + chr(10)

SRC = 'D:/poem/poemcomputer/crates/poem-cli/src/'
# (文件, 原文, 键后缀, 中文, 期望次数)
T = [
 ('agent_runtime.rs','agent recovery failed; a later request may retry','agentRecoveryFailed','智能体恢复失败；之后的请求可能会重试',1),
 ('agent_runtime.rs','failed to persist cancelled background agent task','persistCancelledTaskFailed','无法保存已取消的后台智能体任务',1),
 ('agent_runtime.rs','failed to finalize cancelled background agent supervisor','finalizeCancelledSupervisorFailed','无法收尾已取消的后台智能体监督器',1),
 ('agent_runtime.rs','failed to finalize background agent after task persistence failure','finalizeAfterPersistFailed','任务保存失败后，无法收尾后台智能体',1),
 ('agent_runtime.rs','failed to finalize completed background agent supervisor','finalizeCompletedSupervisorFailed','无法收尾已完成的后台智能体监督器',1),
 ('agent_runtime.rs','failed to finalize failed background agent supervisor','finalizeFailedSupervisorFailed','无法收尾已失败的后台智能体监督器',1),
 ('agent_runtime.rs','cannot persist worker spawn failure','persistSpawnFailureFailed','无法保存工作进程启动失败的记录',1),
 ('agent_runtime.rs','Required MCP server is not configured','requiredMcpNotConfigured','必需的 MCP 服务器未配置',1),
 ('agent_runtime.rs','failed to roll back agent reopen','rollbackReopenFailed','无法回滚智能体的重新打开',1),
 ('agent_worktree.rs','agent worktree lease dropped without explicit finish','worktreeLeaseDropped','智能体工作树租约在未明确结束的情况下被释放',1),
 ('agent_worktree.rs','agent worktree branch kept','worktreeBranchKept','已保留智能体工作树分支',1),
 ('command.rs','no saved unexpired MCP OAuth token at startup','noSavedMcpOauthToken','启动时没有未过期的已保存 MCP OAuth 令牌',1),
 ('compact.rs','ignoring empty compact context state; falling back to transcript','compactStateEmpty','忽略空的压缩上下文状态；回退到对话记录',1),
 ('compact.rs','compact context state is invalid; falling back to transcript','compactStateInvalid','压缩上下文状态无效；回退到对话记录',1),
 ('compound_ai_config.rs','recovering poisoned Compound AI manager during configuration','compoundManagerPoisoned','配置期间正在恢复已损坏的 Compound AI 管理器',1),
 ('mcp_runtime_controller.rs','connected MCP server has no generation; refusing to expose a stale lease','mcpNoGeneration','已连接的 MCP 服务器没有代次信息；拒绝暴露过期的租约',1),
 ('mcp_runtime_controller.rs','rejected MCP channel notification','mcpChannelNotificationRejected','已拒绝 MCP 频道通知',1),
 ('mcp_runtime_controller.rs','MCP channel registration blocked','mcpChannelRegistrationBlocked','MCP 频道注册已被阻止',1),
 ('mcp_workspace_registry.rs','MCP source monitor terminated; restarting passive checks','mcpMonitorTerminated','MCP 来源监视器已终止；正在重启被动检查',1),
 ('memos_cube_worker.rs','Cube worker shutdown failed','cubeWorkerShutdownFailed','Cube 工作进程关闭失败',1),
 ('memos_internal.rs','internal MOS scheduler wake failed; queued tasks remain durable','mosWakeFailed','内部 MOS 调度器唤醒失败；排队的任务仍会保留',1),
 ('memos_internal.rs','internal MOS scheduler pass deferred','mosPassDeferred','内部 MOS 调度器本轮已推迟',1),
 ('memos_internal.rs','internal MOS task deferred','mosTaskDeferred','内部 MOS 任务已推迟',1),
 ('memos_multimodal_pipeline.rs','unreturned skill publication compensation failed','skillCompensationFailed','未返回的技能发布补偿失败',1),
 ('memos_multimodal_pipeline.rs','skill item construction failed before publication','skillItemConstructionFailed','技能条目在发布前构建失败',1),
 ('memos_multimodal_pipeline.rs','OSS skill upload failed','ossSkillUploadFailed','OSS 技能上传失败',1),
 ('memos_multimodal_pipeline.rs','skill ZIP stored without configured serving origin','skillZipNoServingOrigin','技能 ZIP 已保存，但未配置对外访问源',1),
 ('memos_multimodal_pipeline.rs','skill file generation failed','skillFileGenerationFailed','技能文件生成失败',1),
 ('memos_ollama_runtime.rs','Ollama model availability check failed; attempting configured model','ollamaAvailabilityFailed','Ollama 模型可用性检查失败；将尝试使用已配置的模型',2),
 ('memos_polardb_cube.rs','PolarDB keyword scope search failed','polardbKeywordSearchFailed','PolarDB 关键词范围搜索失败',1),
 ('memos_rabbitmq_runtime.rs','AMQP WebLog event is buffered or delivery is uncertain','amqpEventBuffered','AMQP WebLog 事件已缓冲，或投递结果不确定',1),
 ('memos_rabbitmq_runtime.rs','AMQP WebLog event rejected','amqpEventRejected','AMQP WebLog 事件被拒绝',1),
 ('memos_scheduler_runtime.rs','Skill publication recovery deferred','skillPublicationRecoveryDeferred','技能发布恢复已推迟',1),
 ('memos_service_runtime.rs','PRO chat fell back to ordinary chat','proChatFellBack','PRO 对话已回退为普通对话',1),
 ('memos_service_runtime.rs','MOS activation applies only to native HF; generating without KV for this provider','mosActivationNativeHfOnly','MOS 激活仅适用于原生 HF；此提供方将不使用 KV 生成',1),
 ('memos_skill_files.rs','Skill recovery skipped invalid repository descriptor','skillRecoverySkippedDescriptor','技能恢复已跳过无效的仓库描述符',1),
 ('memos_skill_files.rs','Skill recovery deletion deferred','skillRecoveryDeletionDeferred','技能恢复的删除操作已推迟',1),
 ('memos_skill_files.rs','LOCAL publication recovery deferred','localPublicationRecoveryDeferred','LOCAL 发布恢复已推迟',1),
 ('memos_skill_files.rs','removed orphaned Skill staging entries','skillStagingRemoved','已移除孤立的技能暂存条目',1),
 ('memos_skill_oss.rs','OSS recovery skipped invalid descriptor','ossRecoverySkippedDescriptor','OSS 恢复已跳过无效的描述符',1),
 ('memos_skill_oss.rs','OSS recovery deletion deferred','ossRecoveryDeletionDeferred','OSS 恢复的删除操作已推迟',1),
 ('oauth.rs','custom OAuth environment selected without POEM_CODE_CUSTOM_OAUTH_URL','customOauthNoUrl','已选择自定义 OAuth 环境，但未设置 POEM_CODE_CUSTOM_OAUTH_URL',1),
 ('remote_policy.rs','optional remote managed policy is unavailable','remotePolicyUnavailable','可选的远程托管策略不可用',1),
 ('runtime.rs','Managed execution policy could not be loaded; denying outbound network access','managedPolicyLoadFailed','无法加载托管执行策略；已拒绝出站网络访问',1),
 ('runtime.rs','memos automatic chat extraction skipped: no session id','memosExtractionNoSession','已跳过 memos 自动对话提取：没有会话 ID',1),
 ('runtime.rs','memos automatic chat extraction failed','memosExtractionFailed','memos 自动对话提取失败',1),
 ('runtime.rs','ignoring empty context compaction checkpoint','emptyCompactionCheckpoint','忽略空的上下文压缩检查点',1),
 ('session_agent_state.rs','recovering poisoned session agent registry lock','sessionRegistryPoisoned','正在恢复已损坏的会话智能体注册表锁',1),
 ('tui_app.rs','sandbox permission configuration could not be loaded; request denied','sandboxPermissionLoadFailed','无法加载沙箱权限配置；请求已拒绝',1),
 ('tui_app.rs','failed to reload TUI permission settings; denying until configuration is valid','permissionReloadFailed','重新加载 TUI 权限设置失败；在配置有效之前一律拒绝',1),
 ('tui_app.rs','could not release TUI cron scheduler lock','cronLockReleaseFailed','无法释放 TUI 定时任务调度器锁',1),
 ('tui_app.rs','ignored permission reply from a stale Channel registration','channelStalePermissionReply','已忽略来自过期频道注册的权限回复',1),
 ('tui_app.rs','ignored unknown or ambiguous Channel permission reply','channelAmbiguousPermissionReply','已忽略未知或有歧义的频道权限回复',1),
 ('tui_app.rs','ignored message from a stale Channel registration','channelStaleMessage','已忽略来自过期频道注册的消息',1),
 ('tui_app.rs','failed to relay permission request to Channel server','channelRelayFailed','无法把权限请求转发给频道服务器',1),
 ('tui_app.rs','recovering poisoned MCP server manager while rendering IDE status','mcpManagerPoisonedIdeStatus','渲染 IDE 状态时正在恢复已损坏的 MCP 服务器管理器',1),
 ('tui_app.rs','TUI memory scheduler configuration invalid','memorySchedulerConfigInvalid','TUI 记忆调度器配置无效',1),
 ('tui_app.rs','TUI memory scheduler deferred','memorySchedulerDeferred','TUI 记忆调度器已推迟',1),
 ('tui_app.rs','TUI memory scheduler task failed','memorySchedulerTaskFailed','TUI 记忆调度器任务失败',1),
 ('ultrareview.rs','ultrareview: empty-diff outcome was not ContentBlocks (expected user-visible content), aborting','ultrareviewEmptyDiffOutcome','ultrareview：空差异的结果不是 ContentBlocks（应为用户可见内容），已中止',1),
 ('ultrareview.rs','ultrareview: missing-merge-base outcome was not ContentBlocks, aborting','ultrareviewMissingMergeBaseOutcome','ultrareview：缺少合并基点的结果不是 ContentBlocks，已中止',1),
]
# 带参数的两条：(文件, 原整段, 新整段, 键, en, zh)
P = [
 ('oauth.rs',
  '''tracing::error!(
                    "POEM_CODE_CUSTOM_OAUTH_URL is not an approved endpoint: {}",
                    base
                );''',
  '''tracing::error!(
                    "{}",
                    t_with_params("cli.log.customOauthNotApproved", &[("url", base)])
                );''',
  'cli.log.customOauthNotApproved',
  'POEM_CODE_CUSTOM_OAUTH_URL is not an approved endpoint: {url}',
  'POEM_CODE_CUSTOM_OAUTH_URL 不是受信任的端点：{url}'),
 ('terminal_setup.rs',
  '''tracing::warn!(
            "Terminal keymap at {} is not an array after normalization; recreating as empty array",
            keymap_path.display()
        );''',
  '''tracing::warn!(
            "{}",
            t_with_params(
                "cli.log.zedKeymapNotArray",
                &[("path", &keymap_path.display().to_string())]
            )
        );''',
  'cli.log.zedKeymapNotArray',
  'Terminal keymap at {path} is not an array after normalization; recreating as empty array',
  '终端键位映射 {path} 规范化后不是数组；将重建为空数组'),
]

en, zh = {}, {}
files = {}
def load(f):
    if f not in files:
        files[f] = open(SRC + f, encoding='utf-8', newline='').read()
    return files[f]

for f, orig, key, z, expect in T:
    s = load(f)
    lit = '"' + orig + '"'
    n = s.count(lit)
    if n != expect:
        sys.exit(f'COUNT MISMATCH {f}: {orig!r} found {n}, expected {expect}')
    k = 'cli.log.' + key
    files[f] = s.replace(lit, '"{}", t("' + k + '")')
    en[k] = orig; zh[k] = z
for f, old, new, k, e, z in P:
    s = load(f)
    if CRLF in s:
        old = old.replace(LF, CRLF)
        new = new.replace(LF, CRLF)
    if s.count(old) != 1:
        sys.exit(f'COUNT MISMATCH {f}: param block')
    files[f] = s.replace(old, new)
    en[k] = e; zh[k] = z

# 补 import
for f, imp in (('command.rs', 'use poem_i18n::t;'), ('memos_rabbitmq_runtime.rs', 'use poem_i18n::t;')):
    s = load(f)
    if 'use poem_i18n' not in s:
        i = s.index(LF + 'use ') + 1
        files[f] = s[:i] + imp + (CRLF if CRLF in s else LF) + s[i:]

for f, s in files.items():
    open(SRC + f, 'w', encoding='utf-8', newline='').write(s)
json.dump({'en': en, 'zh': zh}, open('D:/poem/poemcomputer/i18n_migration/fragments/L1.json', 'w', encoding='utf-8'), ensure_ascii=False, indent=2)
print('ok', len(en), 'keys', len(files), 'files')
