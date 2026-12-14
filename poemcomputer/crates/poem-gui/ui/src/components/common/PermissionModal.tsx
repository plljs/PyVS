import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { Shield, ShieldCheck, ShieldX, AlertTriangle, Clock3 } from 'lucide-react';
import type { PermissionDecision } from '../../stores/usePermissionStore';
import type { PermissionDiagnostics } from '../../stores/usePermissionStore';
import { createPortal } from 'react-dom';
import { useEffect, useRef, useState } from 'react';
import { useI18n, translate } from '../../i18n';
import { useConfigStore } from '../../stores/useConfigStore';
import { StructuredToolValue } from './StructuredToolValue';
import { CodeBlock, inferCodeLanguage } from './CodeBlock';
import { PermissionIdeDiff } from './PermissionIdeDiff';

interface PermissionRequest {
  id: string;
  toolName: string;
  parameters: Record<string, unknown>;
  reason: string;
  requestId: string;
  workerName?: string | null;
  sessionId?: string | null;
  riskLevel?: string;
  supportedDecisions?: PermissionDecision[];
  permissionUpdateDestinations?: string[];
  suggestedAlwaysRule?: string | null;
  diagnostics?: PermissionDiagnostics;
}

interface PermissionModalProps {
  request: PermissionRequest;
  queueLength?: number;
  queue?: PermissionRequest[];
  sessionTitle?: string;
  submitting?: boolean;
  submissionError?: string;
  onAllow: () => void;
  onAllowSession: () => void;
  onAllowPoemSession: () => void;
  onAllowGlobalPoemSession: () => void;
  onApplySuggestions: () => void;
  onDeny: (feedback?: string) => void;
  onAlwaysAllow: (editedRule?: string) => void;
  onLater: () => void;
}

export function PermissionModal({ request, queueLength = 1, queue = [], sessionTitle, submitting = false, submissionError, onAllow, onAllowSession, onAllowPoemSession, onAllowGlobalPoemSession, onApplySuggestions, onDeny, onAlwaysAllow, onLater }: PermissionModalProps) {
  useLocaleRefresh();
  const { t } = useI18n();
  const supported = new Set<PermissionDecision>(request.supportedDecisions || ['allow', 'always_allow', 'deny']);
  const risk = riskPresentation(request.riskLevel);
  const [feedback, setFeedback] = useState('');
  const [editedRule, setEditedRule] = useState(request.suggestedAlwaysRule || '');
  // 只有用户真的改了规则文本，“始终允许”才写持久规则；否则（有会话时）只对当前会话生效。
  const editedRuleChanged = editedRule.trim() !== (request.suggestedAlwaysRule || '').trim();
  const dialogRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    dialogRef.current?.focus();
    return () => { if (previous?.isConnected) previous.focus(); };
  }, [request.requestId]);
  useEffect(() => {
    setFeedback('');
    setEditedRule(request.suggestedAlwaysRule || '');
  }, [request.requestId, request.suggestedAlwaysRule]);
  return createPortal(
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 9030, pointerEvents: 'auto' }}
    >
      <div
        className="permission-dialog modal-content modal-surface glass-dialog flex w-full max-w-2xl flex-col overflow-hidden"
        role="dialog"
        ref={dialogRef}
        tabIndex={-1}
        onKeyDown={(event) => {
          if (event.key !== 'Tab') return;
          const controls = [...(dialogRef.current?.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), textarea:not(:disabled), summary, [tabindex="0"]') || [])].filter(element => element.getClientRects().length > 0 && !element.closest('fieldset:disabled'));
          const first = controls[0], last = controls[controls.length - 1];
          if (!first) { event.preventDefault(); return; }
          if (event.shiftKey && (document.activeElement === first || document.activeElement === dialogRef.current)) { event.preventDefault(); last.focus(); }
          else if (!event.shiftKey && (document.activeElement === last || document.activeElement === dialogRef.current)) { event.preventDefault(); first.focus(); }
        }}
        aria-modal="true"
        aria-labelledby="permission-dialog-title"
        aria-busy={submitting}
        style={{ pointerEvents: 'auto' }}
      >
        {/* Header */}
        <div
          className="flex shrink-0 items-center gap-2 p-4"
          style={{
            borderBottom: '1px solid var(--glass-border)',
            color: 'var(--color-text-primary)',
          }}
        >
          <AlertTriangle className="w-5 h-5" style={{ color: 'var(--color-warning)' }} />
          <h2 id="permission-dialog-title" className="flex-1 text-lg font-semibold">{t('permission.title')}</h2>
          {queueLength > 1 && (
            <span
              className="glass-chip ml-auto rounded px-2 py-1 text-xs"
              style={{
                color: 'var(--color-text-secondary)',
              }}
            >
              {t('permission.queueCount', { count: queueLength })}
            </span>
          )}
          <button
            type="button"
            onClick={onLater}
            className="ml-2 rounded px-2 py-1 text-xs transition-fast hover:bg-black/5 dark:hover:bg-white/5"
            style={{ color: 'var(--color-text-secondary)' }}
          >
            {t('permission.later')}
          </button>
        </div>

        {/* Content */}
        <div className="min-h-0 overflow-y-auto p-4 space-y-3">
          <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
            {t('permission.requestIntro')}
          </p>

          <div
            className="glass-inset p-3 rounded-lg"
          >
            {sessionTitle && (
              <div className="glass-chip mb-3 rounded px-2 py-1.5 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('permission.session')}: <span style={{ color: 'var(--color-text-primary)' }}>{sessionTitle}</span>
              </div>
            )}
            {request.sessionId && (
              <div className="mb-3 break-all text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('permission.session')}: {request.sessionId}
              </div>
            )}
            {request.workerName && (
              <div className="glass-chip mb-3 rounded px-2 py-1.5 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('agents.subAgents')}: <span style={{ color: 'var(--color-text-primary)' }}>{request.workerName}</span>
              </div>
            )}
            <div className="flex items-center gap-2 mb-2">
              <Shield className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />
              <span className="font-medium" style={{ color: 'var(--color-text-primary)' }}>
                {request.toolName}
              </span>
              <span
                className="ml-auto rounded px-2 py-0.5 text-[11px] font-medium"
                style={{ backgroundColor: risk.background, color: risk.color }}
              >
                {risk.label}
              </span>
            </div>
            <p className="text-xs mb-2" style={{ color: 'var(--color-text-secondary)' }}>
              {request.reason || t('common.noReason')}
            </p>
            {filesystemTarget(request) && (
              <div
                className="mt-3 rounded-lg p-3"
                style={{
                  backgroundColor: 'rgba(245, 158, 11, 0.10)',
                  border: '1px solid rgba(245, 158, 11, 0.30)',
                }}
              >
                <div className="text-xs font-semibold" style={{ color: 'var(--color-warning)' }}>
                  {request.toolName}  {translateCurrent("ui.text.5927bd95b286")} </div>
                <div className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                  {request.toolName}  {translateCurrent("ui.text.a5af6f2edb01")} </div>
                <code
                  className="mt-2 block max-h-24 overflow-auto break-all rounded px-2 py-1.5 text-xs"
                  style={{
                    backgroundColor: 'rgba(0, 0, 0, 0.12)',
                    color: 'var(--color-text-primary)',
                  }}
                >
                  {filesystemTarget(request)}
                </code>
                {filesystemOperation(request) && (
                  <div className="mt-1 text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>
                     {translateCurrent("ui.text.c19eeeca947a")}{filesystemOperation(request)}
                  </div>
                )}
              </div>
            )}
            {toolDescription(request.toolName, t)}
            {['edit', 'write'].includes(request.toolName.trim().toLowerCase()) && (
              <PermissionIdeDiff key={request.requestId} requestId={request.requestId} disabled={submitting} />
            )}
            {request.parameters && Object.keys(request.parameters).length > 0 && (
              <div className="mt-2">
                <div
                  className="glass-chip text-xs p-2 rounded overflow-auto max-h-64"
                  style={{
                    color: 'var(--color-text-primary)',
                  }}
                >
                  <PermissionParameters value={request.parameters} />
                </div>
              </div>
            )}
            {request.permissionUpdateDestinations && request.permissionUpdateDestinations.length > 0 && (
              <div className="mt-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('permission.scope')}: {request.permissionUpdateDestinations.map(permissionDestinationLabel).join('、')}
              </div>
            )}
          </div>

          {request.diagnostics && <PermissionDiagnosticsPanel diagnostics={request.diagnostics} t={t} />}

          {queue.length > 1 && (
            <div
              className="glass-inset rounded-lg p-2"
            >
              <div className="mb-1.5 text-xs font-medium" style={{ color: 'var(--color-text-secondary)' }}>
                {t('permission.queueTitle')}
              </div>
              <div className="max-h-28 space-y-1 overflow-auto">
                {queue.map((item, index) => (
                  <div
                    key={item.requestId}
                    className="flex min-w-0 items-center gap-2 rounded px-2 py-1 text-xs"
                    style={{
                      backgroundColor: item.requestId === request.requestId ? 'rgba(59, 130, 246, 0.12)' : 'transparent',
                      color: item.requestId === request.requestId ? 'var(--color-text-primary)' : 'var(--color-text-secondary)',
                    }}
                  >
                    <span className="shrink-0 tabular-nums">{index + 1}</span>
                    <span className="min-w-0 flex-1 truncate">{item.toolName}</span>
                    <span className="shrink-0 truncate">{item.requestId === request.requestId ? t('permission.current') : t('permission.waiting')}</span>
                  </div>
                ))}
              </div>
            </div>
          )}

          <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            {t('permission.warning')}
          </p>
          {supported.has('always_allow') && request.suggestedAlwaysRule && (
            <label className="block space-y-1.5 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              <span>{t('permission.alwaysAllowEditable')}</span>
              <input
                value={editedRule}
                onChange={(event) => setEditedRule(event.target.value)}
                className="glass-inset w-full rounded px-3 py-2 font-mono text-xs outline-none"
                style={{ color: 'var(--color-text-primary)' }}
                spellCheck={false}
              />
              <span>{t('permission.alwaysAllowValidation')}</span>
            </label>
          )}
          <details className="permission-feedback text-xs" style={{ color: 'var(--color-text-secondary)' }}><summary className="cursor-pointer py-2">{t('permission.denyFeedback')}</summary><label className="block space-y-1.5">
            <span>{t('permission.denyFeedback')}</span>
            <textarea
              value={feedback}
              onChange={(event) => setFeedback(event.target.value)}
              className="glass-inset min-h-16 w-full resize-y rounded px-3 py-2 text-xs outline-none"
              style={{ color: 'var(--color-text-primary)' }}
              maxLength={2000}
              placeholder={t('permission.denyFeedbackPlaceholder')}
            />
          </label></details>
        </div>

        {/* Footer */}
        <div
          className="permission-actions flex shrink-0 flex-wrap items-center gap-2 p-4"
          style={{ borderTop: '1px solid var(--glass-border)' }}
        >
          {submissionError && <p role="alert" className="w-full break-words text-sm" style={{ color: 'var(--color-danger)' }}>{submissionError}</p>}
          <fieldset disabled={submitting} className="flex w-full min-w-0 flex-wrap items-center gap-2 disabled:opacity-60">
          <button type="button"
            onClick={() => onDeny(feedback.trim() || undefined)}
            className="glass-button flex items-center gap-2 px-4 py-2 rounded-lg transition-all"
            style={{
              backgroundColor: 'rgba(214, 73, 63, 0.1)',
              color: 'var(--color-danger)',
            }}
          >
            <ShieldX className="w-4 h-4" />
            {t('permission.deny')}
          </button>
          <div className="flex w-full min-w-0 flex-wrap justify-end gap-2">
            {supported.has('apply_suggestions') && (
              <button onClick={onApplySuggestions} className="glass-button flex items-center gap-2 px-4 py-2 rounded-lg transition-all" style={{ backgroundColor: 'rgba(59, 130, 246, 0.1)', color: 'var(--color-accent)' }}>
                <ShieldCheck className="w-4 h-4" />
                {t('permission.applySuggestions')}
              </button>
            )}
            {supported.has('allow_session') && (
              <button onClick={onAllowSession} className="glass-button flex items-center gap-2 px-4 py-2 rounded-lg transition-all" style={{ backgroundColor: 'rgba(59, 130, 246, 0.1)', color: 'var(--color-accent)' }}>
                <Clock3 className="w-4 h-4" />
                {t('permission.allowThisSession')}
              </button>
            )}
            {supported.has('allow_poem_session') && (
              <button onClick={onAllowPoemSession} className="glass-button flex items-center gap-2 px-4 py-2 rounded-lg transition-all" style={{ backgroundColor: 'rgba(59, 130, 246, 0.1)', color: 'var(--color-accent)' }}>
                <Clock3 className="w-4 h-4" />
                {t('permission.allowThisSession')}{t('permission.allowProjectPoem')}
              </button>
            )}
            {supported.has('allow_global_poem_session') && (
              <button onClick={onAllowGlobalPoemSession} className="glass-button flex items-center gap-2 px-4 py-2 rounded-lg transition-all" style={{ backgroundColor: 'rgba(59, 130, 246, 0.1)', color: 'var(--color-accent)' }}>
                <Clock3 className="w-4 h-4" />
                {t('permission.allowThisSession')}{t('permission.allowGlobalPoem')}
              </button>
            )}
            {supported.has('always_allow') && (
              <button onClick={() => onAlwaysAllow(request.sessionId && !editedRuleChanged ? undefined : (editedRule.trim() || undefined))} className="glass-button flex items-center gap-2 px-4 py-2 rounded-lg transition-all" style={{ backgroundColor: 'rgba(59, 130, 246, 0.1)', color: 'var(--color-accent)' }}>
                <ShieldCheck className="w-4 h-4" />
                {request.sessionId && !editedRuleChanged ? t('permission.alwaysAllowSession') : t('permission.alwaysAllow')}
              </button>
            )}
            <button
              onClick={onAllow}
              className="flex items-center gap-2 px-4 py-2 rounded-lg transition-all"
              style={{
                backgroundColor: 'var(--color-accent)',
                color: 'white',
              }}
            >
              <ShieldCheck className="w-4 h-4" />
              {t('permission.allow')}
            </button>
          </div>
          </fieldset>
        </div>
      </div>
    </div>,
    document.body
  );
}

function riskPresentation(level?: string) {
  switch (level) {
    case 'high':
      return { label: translate(useConfigStore.getState().config?.language, 'permission.riskHigh'), color: 'var(--color-danger)', background: 'rgba(214, 73, 63, 0.12)' };
    case 'low':
      return { label: translate(useConfigStore.getState().config?.language, 'permission.riskLow'), color: 'var(--color-success)', background: 'rgba(34, 197, 94, 0.12)' };
    default:
      return { label: translate(useConfigStore.getState().config?.language, 'permission.riskMedium'), color: 'var(--color-warning)', background: 'rgba(245, 158, 11, 0.12)' };
  }
}

function permissionDestinationLabel(destination: string) {
  switch (destination) {
    case 'session': return translate(useConfigStore.getState().config?.language, 'permission.destSession');
    case 'userSettings': return translate(useConfigStore.getState().config?.language, 'permission.destUserSettings');
    case 'projectSettings': return translate(useConfigStore.getState().config?.language, 'permission.destProjectSettings');
    case 'localSettings': return translate(useConfigStore.getState().config?.language, 'permission.destLocalSettings');
    case 'cliArg': return translate(useConfigStore.getState().config?.language, 'permission.destCliArg');
    default: return destination;
  }
}

function PermissionParameters({ value }: { value: Record<string, unknown> }) {
  useLocaleRefresh();
  const description = firstString(value.description, value.reason);
  const command = firstString(value.command, value.cmd, value.shell_command, value.script);
  const rest: Record<string, unknown> = {};
  for (const [key, item] of Object.entries(value)) {
    if (
      item === undefined ||
      item === null ||
      item === '' ||
      ['description', 'reason', 'command', 'cmd', 'shell_command', 'script'].includes(key)
    ) {
      continue;
    }
    rest[key] = item;
  }

  if (!description && !command) {
    return <StructuredToolValue value={value} />;
  }

  return (
    <div className="space-y-2">
      {description && (
        <div className="font-medium" style={{ color: 'var(--color-text-primary)' }}>
          {description}
        </div>
      )}
      {command && (
        <CodeBlock
          code={command}
          language={inferCodeLanguage(command)}
          compact
          maxHeight="220px"
        />
      )}
      {Object.keys(rest).length > 0 && <StructuredToolValue value={rest} />}
    </div>
  );
}

function PermissionDiagnosticsPanel({ diagnostics, t }: { diagnostics: PermissionDiagnostics; t: (key: string, params?: Record<string, string | number>) => string }) {
  useLocaleRefresh();
  const hasDetails = diagnostics.updateDiff.length > 0 || diagnostics.existingRules.length > 0 || diagnostics.shadowedRules.length > 0 || diagnostics.managedRulesOnly;
  if (!hasDetails) return null;
  return (
    <details className="glass-inset rounded-lg p-3 text-xs" open={diagnostics.shadowedRules.length > 0 || diagnostics.managedRulesOnly}>
      <summary className="cursor-pointer font-medium" style={{ color: 'var(--color-text-primary)' }}>
        {t('permission.diagnosticsTitle')}
      </summary>
      <div className="mt-3 space-y-3" style={{ color: 'var(--color-text-secondary)' }}>
        {diagnostics.managedRulesOnly && (
          <div className="rounded px-2 py-1.5" style={{ backgroundColor: 'rgba(214, 73, 63, 0.1)', color: 'var(--color-danger)' }}>
            {t('permission.managedPolicyWarning')}
          </div>
        )}
        {diagnostics.updateDiff.length > 0 && (
          <DiagnosticGroup title={t('permission.updateThisRequest')}>
            {diagnostics.updateDiff.map((update, index) => (
              <div key={`${update.operation}-${index}`} className="rounded border p-2" style={{ borderColor: 'var(--glass-border)' }}>
                <div className="flex flex-wrap gap-2">
                  <code>{update.operation}</code>
                  {update.behavior && <span>{update.behavior}</span>}
                  <span>{permissionDestinationLabel(update.destination)}</span>
                  <span>{update.persistent ? t('permission.persistToSettings') : t('permission.currentSessionOnly')}</span>
                  {!update.effective && <span style={{ color: 'var(--color-danger)' }}>{t('permission.blockedByManagedPolicy')}</span>}
                </div>
                {update.mode && <div className="mt-1">{t('permission.mode')}: <code>{update.mode}</code></div>}
                {[...update.rules, ...update.directories].map((value) => <code key={value} className="mt-1 block break-all">{value}</code>)}
              </div>
            ))}
          </DiagnosticGroup>
        )}
        {diagnostics.existingRules.length > 0 && (
          <DiagnosticGroup title={t('permission.existingRules')}>
            {diagnostics.existingRules.map((rule, index) => (
              <div key={`${rule.source}-${rule.rule}-${index}`} className="rounded border p-2" style={{ borderColor: rule.matchesRequest ? 'var(--color-accent)' : 'var(--glass-border)' }}>
                <div className="flex flex-wrap gap-2">
                  <span>{rule.behavior}</span><span>{permissionDestinationLabel(rule.source)}</span>
                  {rule.matchesRequest && <span style={{ color: 'var(--color-accent)' }}>{t('permission.matchesCurrentRequest')}</span>}
                  {!rule.active && <span style={{ color: 'var(--color-danger)' }}>{t('permission.inactiveUnderPolicy')}</span>}
                </div>
                <code className="mt-1 block break-all">{rule.rule}</code>
                {rule.sourcePath && <div className="mt-1 break-all">{translate(useConfigStore.getState().config?.language, 'permission.source')}：{rule.sourcePath}</div>}
              </div>
            ))}
          </DiagnosticGroup>
        )}
        {diagnostics.shadowedRules.length > 0 && (
          <DiagnosticGroup title={t('permission.shadowedRules')}>
            {diagnostics.shadowedRules.map((item, index) => (
              <div key={`${item.rule}-${index}`} className="rounded p-2" style={{ backgroundColor: 'rgba(245, 158, 11, 0.1)' }}>
                <code className="block break-all">{item.rule}</code>
                <div className="mt-1">{item.reason}</div>
                <div className="mt-1">{t('permission.blockingRule')}: <code>{item.shadowedBy}</code>（{permissionDestinationLabel(item.shadowedBySource)}）</div>
                <div className="mt-1">{t('permission.suggestion')}: {item.fix}</div>
              </div>
            ))}
          </DiagnosticGroup>
        )}
      </div>
    </details>
  );
}

function DiagnosticGroup({ title, children }: { title: string; children: React.ReactNode }) {
  useLocaleRefresh();
  return <section className="space-y-1.5"><div className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{title}</div>{children}</section>;
}

function firstString(...values: unknown[]): string | undefined {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) {
      return value.trim();
    }
  }
  return undefined;
}

/** Extract a filesystem target from the protocol request. Path requests from
 * the sandbox bridge carry `path`/`operation` in the tool parameters; older
 * callers may use `filePath`, `cwd`, or `directory`. Keeping this logic in the
 * modal guarantees the user always sees an actionable access prompt instead
 * of an opaque "filesystem denied" error. */
function filesystemTarget(request: PermissionRequest): string | undefined {
  const params = request.parameters || {};
  return firstString(
    params.path,
    params.filePath,
    params.file_path,
    params.directory,
    params.cwd,
    params.target,
    params.targetPath,
  );
}

function filesystemOperation(request: PermissionRequest): string | undefined {
  const params = request.parameters || {};
  return firstString(params.operation, params.access, params.mode, params.permission);
}

function toolDescription(toolName: string, t: (key: string) => string): React.ReactNode {
  const key = `permission.toolDescription.${toolName}`;
  const desc = t(key);
  // 如果翻译 key 不存在（返回原始 key），则不显示
  if (desc === key) return null;
  return (
    <div
      className="glass-inset p-3 rounded-lg mb-2 text-xs"
      style={{
        color: 'var(--color-text-primary)',
        backgroundColor: 'rgba(59, 130, 246, 0.06)',
        border: '1px solid rgba(59, 130, 246, 0.12)',
      }}
    >
      {desc}
    </div>
  );
}
