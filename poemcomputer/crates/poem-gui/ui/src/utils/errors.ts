import { translate, type I18nKey } from '../i18n';
import { useConfigStore } from '../stores/useConfigStore';

export interface GuiErrorDTO {
  code: string;
  message_key?: string;
  messageKey?: string;
  params?: Record<string, unknown>;
  detail?: string;
  retryable?: boolean;
  source?: string;
  provider_code?: string;
  providerCode?: string;
}

const codeToMessageKey: Record<string, I18nKey> = {
  'legacy.backend_error': 'legacy.backend_error',
  'gui.event_emit_failed': 'gui.eventEmitFailed',
  'gui.attachment.invalid_path': 'gui.attachment.invalidPath',
  'gui.attachment.workspace_invalid': 'gui.attachment.workspaceInvalid',
  'gui.attachment.outside_workspace': 'gui.attachment.outsideWorkspace',
  'gui.attachment.not_file': 'gui.attachment.notFile',
  'gui.attachment.too_large': 'gui.attachment.tooLarge',
  'gui.attachment.unsupported': 'gui.attachment.unsupported',
  'gui.attachment.read_failed': 'gui.attachment.readFailed',
  'gui.clipboard.open_failed': 'gui.clipboard.openFailed',
  'gui.clipboard.read_failed': 'gui.clipboard.readFailed',
  'gui.clipboard.write_failed': 'gui.clipboard.writeFailed',
  'gui.ask_user_question.not_found': 'gui.ask_user_question.notFound',
  'gui.ask_user_question.finished': 'gui.ask_user_question.finished',
  'gui.session.not_found': 'gui.session.notFound',
  'gui.session.no_current': 'gui.session.noCurrent',
  'gui.session.serialize_failed': 'gui.session.serializeFailed',
  'gui.session.unsupported_export_format': 'gui.session.unsupportedExportFormat',
  'gui.session.delete_failed': 'gui.session.deleteFailed',
  'gui.session.update_title_failed': 'gui.session.updateTitleFailed',
  'gui.session.clear_failed': 'gui.session.clearFailed',
  'gui.session.truncate_failed': 'gui.session.truncateFailed',
  'gui.config.invalid': 'gui.config.invalid',
  'gui.config.save_failed': 'gui.config.saveFailed',
  'gui.config.load_failed': 'gui.config.loadFailed',
  'gui.sandbox.load_failed': 'gui.sandbox.loadFailed',
  'gui.sandbox.save_failed': 'gui.sandbox.saveFailed',
  'gui.sandbox.reset_failed': 'gui.sandbox.resetFailed',
  'gui.prompt.load_failed': 'gui.prompt.loadFailed',
  'gui.prompt.save_failed': 'gui.prompt.saveFailed',
  'gui.prompt.delete_failed': 'gui.prompt.deleteFailed',
  'gui.prompt.export_failed': 'gui.prompt.exportFailed',
  'gui.prompt.invalid_json': 'gui.prompt.invalidJson',
  'gui.prompt.import_failed': 'gui.prompt.importFailed',
  'gui.mcp.not_found': 'gui.mcp.notFound',
  'gui.mcp.load_failed': 'gui.mcp.loadFailed',
  'gui.mcp.update_failed': 'gui.mcp.updateFailed',
  'gui.working_directory.invalid': 'gui.workingDirectory.invalid',
  'gui.working_directory.empty': 'gui.workingDirectory.empty',
  'gui.runtime.load_failed': 'gui.runtime.loadFailed',
  'gui.query.not_running': 'gui.query.notRunning',
  'gui.api_key.required': 'gui.apiKey.required',
  'gui.connection.failed': 'gui.connection.failed',
  'gui.permission.event_emit_failed': 'gui.permission.resolveFailed',
  'gui.permission.request_missing': 'gui.permission.invalidResponse',
  'gui.permission.invalid_decision': 'gui.permission.invalidResponse',
  'gui.permission.cancelled': 'gui.permission.resolveFailed',
  'gui.permission.timed_out': 'gui.permission.resolveFailed',
  'gui.permission.invalid_response': 'gui.permission.invalidResponse',
  'gui.permission.resolve_failed': 'gui.permission.resolveFailed',
  'gui.permission.persistence_failed': 'gui.permission.resolveFailed',
  'gui.permission.rule_validation_failed': 'gui.permission.invalidResponse',
  'gui.query.failed': 'gui.query.failed',
  'gui.query.cancelled': 'gui.query.cancelled',
  'gui.task.load_failed': 'gui.task.loadFailed',
  'gui.task.no_current_session': 'gui.task.noCurrentSession',
  'gui.task.invalid_session': 'gui.task.invalidSession',
  'gui.task.context_failed': 'gui.task.contextFailed',
  'gui.task.work_graph_failed': 'gui.task.workGraphFailed',
  'gui.task.events_failed': 'gui.task.eventsFailed',
  'gui.task.mailboxes_failed': 'gui.task.mailboxesFailed',
  'gui.task.transcript_failed': 'gui.task.transcriptFailed',
  'gui.task.create_failed': 'gui.task.createFailed',
  'gui.task.invalid_status': 'gui.task.invalidStatus',
  'gui.task.invalid_id': 'gui.task.invalidId',
  'gui.task.mutation_failed': 'gui.task.mutationFailed',
  'gui.task.delete_failed': 'gui.task.deleteFailed',
  'gui.task.clear_failed': 'gui.task.clearFailed',
  'gui.sandbox.invalid_json': 'gui.sandbox.invalidJson',
  'gui.agent.load_failed': 'gui.agent.loadFailed',
  'gui.agent.not_found': 'gui.agent.notFound',
  'gui.agent.prompt_required': 'gui.agent.promptRequired',
  'gui.agent.validation_failed': 'gui.agent.validationFailed',
  'gui.agent.save_failed': 'gui.agent.saveFailed',
  'gui.agent.launch_failed': 'gui.agent.launchFailed',
  'gui.agent.worker_operation_failed': 'gui.agent.workerOperationFailed',

  // 一些旧版 GUI 命令使用 i18n key 本身作为 `code`。
  'gui.ask_user_question.notFound': 'gui.ask_user_question.notFound',
  'gui.session.notFound': 'gui.session.notFound',
  'gui.session.noCurrent': 'gui.session.noCurrent',
  'gui.session.serializeFailed': 'gui.session.serializeFailed',
  'gui.session.unsupportedExportFormat': 'gui.session.unsupportedExportFormat',
  'gui.session.deleteFailed': 'gui.session.deleteFailed',
  'gui.session.updateTitleFailed': 'gui.session.updateTitleFailed',
  'gui.session.clearFailed': 'gui.session.clearFailed',
  'gui.session.truncateFailed': 'gui.session.truncateFailed',
  'gui.config.saveFailed': 'gui.config.saveFailed',
  'gui.config.loadFailed': 'gui.config.loadFailed',
  'gui.mcp.notFound': 'gui.mcp.notFound',
  'gui.mcp.loadFailed': 'gui.mcp.loadFailed',
  'gui.mcp.updateFailed': 'gui.mcp.updateFailed',
  'gui.workingDirectory.invalid': 'gui.workingDirectory.invalid',
  'gui.workingDirectory.empty': 'gui.workingDirectory.empty',
  'gui.runtime.loadFailed': 'gui.runtime.loadFailed',
  'gui.query.notRunning': 'gui.query.notRunning',
  'gui.query.alreadyRunning': 'gui.query.alreadyRunning',
  'gui.query.draftLockFailed': 'gui.query.draftLockFailed',
  'gui.query.taskFailed': 'gui.query.taskFailed',
  'gui.session.persistenceFailed': 'gui.session.persistenceFailed',
  'gui.apiKey.required': 'gui.apiKey.required',
  'gui.permission.invalidDecision': 'gui.permission.invalidDecision',
  'gui.permission.invalidResponse': 'gui.permission.invalidResponse',
  'gui.permission.resolveFailed': 'gui.permission.resolveFailed',
  'gui.task.loadFailed': 'gui.task.loadFailed',
  'gui.task.noCurrentSession': 'gui.task.noCurrentSession',
  'gui.task.invalidSession': 'gui.task.invalidSession',
  'gui.task.contextFailed': 'gui.task.contextFailed',
  'gui.task.workGraphFailed': 'gui.task.workGraphFailed',
  'gui.task.eventsFailed': 'gui.task.eventsFailed',
  'gui.task.mailboxesFailed': 'gui.task.mailboxesFailed',
  'gui.task.transcriptFailed': 'gui.task.transcriptFailed',
  'gui.task.createFailed': 'gui.task.createFailed',
  'gui.task.invalidStatus': 'gui.task.invalidStatus',
  'gui.task.invalidId': 'gui.task.invalidId',
  'gui.task.mutationFailed': 'gui.task.mutationFailed',
  'gui.task.deleteFailed': 'gui.task.deleteFailed',
  'gui.task.clearFailed': 'gui.task.clearFailed',
  'gui.sandbox.invalidJson': 'gui.sandbox.invalidJson',
  'gui.agent.loadFailed': 'gui.agent.loadFailed',
  'gui.agent.notFound': 'gui.agent.notFound',
  'gui.agent.promptRequired': 'gui.agent.promptRequired',
  'gui.agent.validationFailed': 'gui.agent.validationFailed',
  'gui.agent.saveFailed': 'gui.agent.saveFailed',
  'gui.agent.launchFailed': 'gui.agent.launchFailed',
  'gui.agent.workerOperationFailed': 'gui.agent.workerOperationFailed',
};

function parseErrorObject(error: unknown): Record<string, unknown> | undefined {
  if (typeof error === 'string') {
    try {
      const parsed: unknown = JSON.parse(error);
      return typeof parsed === 'object' && parsed !== null ? parsed as Record<string, unknown> : undefined;
    } catch {
      return undefined;
    }
  }
  return typeof error === 'object' && error !== null ? error as Record<string, unknown> : undefined;
}

/** Only explicit control metadata counts; a tool's text may quote cancellation. */
export function isQueryCancellation(error: unknown): boolean {
  const value = parseErrorObject(error);
  const category = value?.errorType ?? value?.error_type;
  if (category) return category === 'cancelled';
  const code = String(value?.code ?? value?.error_code ?? '');
  if (['gui.query.cancelled', '0xP0003021', '0xP0011004'].includes(code)) return true;
  if (code && !['gui.query.failed', 'legacy.backend_error', '0xP0003041'].includes(code)) return false;
  // Old persisted rounds lost the type, but retained the stable error envelope.
  // Anchor to its prefix so quoted tool output cannot cancel a running query.
  const detail = String(value?.detail ?? value?.message ?? (typeof error === 'string' ? error : ''));
  return /^\s*\[0xP(?:0003021|0011004)\](?:\s|$)/.test(detail)
    || /^\s*\[0xP0003041\][^\[\r\n]*\[0xP0011004\](?:\s|$)/.test(detail);
}

export function normalizeInvokeError(error: unknown): GuiErrorDTO {
  const value = parseErrorObject(error);
  if (value) {
    const params = value.params && typeof value.params === 'object'
      ? value.params as Record<string, unknown>
      : {};
    const messageKey = typeof value.message_key === 'string' ? value.message_key
      : typeof value.messageKey === 'string' ? value.messageKey
      : typeof params.messageKey === 'string' ? params.messageKey : undefined;
    const code = typeof value.code === 'string' ? value.code
      : typeof value.error_code === 'string' ? value.error_code
      : 'legacy.backend_error';
    return {
      code,
      message_key: messageKey,
      params,
      detail: typeof value.detail === 'string' ? value.detail
        : typeof value.message === 'string' ? value.message : undefined,
      retryable: value.retryable === true,
      source: typeof value.source === 'string' ? value.source : undefined,
      provider_code: typeof value.provider_code === 'string' ? value.provider_code
        : typeof value.providerCode === 'string' ? value.providerCode : undefined,
    };
  }
  return { code: 'legacy.backend_error', params: {}, detail: typeof error === 'string' ? error : undefined };
}

export function formatInvokeError(error: unknown, language?: string): string {
  language ??= useConfigStore.getState().config?.language;
  const normalized = normalizeInvokeError(error);
  const key = normalized.message_key ?? codeToMessageKey[normalized.code] ?? 'gui.unknownError';
  const params = {
    ...normalized.params,
    detail: normalized.detail || translate(language, 'common.unknownError'),
  } as Record<string, string | number>;
  const translated = translate(language, key as I18nKey, params);
  return translated === key ? normalized.detail || translate(language, 'common.unknownError') : translated;
}

/** 从授权门禁类错误文本中提取需要授权的 MCP 服务器名（TUI/CLI/工具层的文案都包含 `/mcp grant <name>` 或 consent for `<name>`）。 */
export function mcpConsentServerFromError(message: string): string | null {
  const match = message.match(/consent for `([^`]+)`/) ?? message.match(/\/mcp grant ([^\s`.,;)）。]+)/) ?? message.match(/"([^"]+)" (?:启动前需要授权|requires authorization)/);
  return match ? match[1] : null;
}
