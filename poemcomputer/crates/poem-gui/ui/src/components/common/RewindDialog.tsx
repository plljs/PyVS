import { useEffect, useMemo, useState } from 'react';
import { createPortal } from 'react-dom';
import { invoke } from '@tauri-apps/api/core';
import { AlertTriangle, Loader2, RotateCcw, X } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useMessageStore } from '../../stores/useMessageStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError } from '../../utils/errors';

interface GuiRollbackWarning {
  toolName: string;
  resource: string;
  reason: string;
  manualAction: string;
  reversibility: string;
}

interface GuiRollbackPlan {
  sessionId: string;
  targetMessageId: string;
  removedMessageCount: number;
  restorableFileCount: number;
  warnings: GuiRollbackWarning[];
  requiresManualIntervention: boolean;
}

export function RewindDialog() {
  const open = useUIStore((state) => state.showRewindDialog);
  const close = useUIStore((state) => state.closeRewindDialog);
  const requestedTargetId = useUIStore((state) => state.rewindTargetMessageId);
  const addToast = useUIStore((state) => state.addToast);
  const messages = useMessageStore((state) => state.messages);
  const loadMessages = useMessageStore((state) => state.loadMessages);
  const sessionId = useSessionStore((state) => state.currentSession?.id);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [plan, setPlan] = useState<GuiRollbackPlan | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const { t } = useI18n();
  const candidates = useMemo(
    () => messages.filter((message) => message.role === 'user' && message.status !== 'command'),
    [messages],
  );

  useEffect(() => {
    if (!open) return;
    const next = requestedTargetId && candidates.some((message) => message.id === requestedTargetId)
      ? requestedTargetId
      : candidates[0]?.id || null;
    setSelectedId(next);
  }, [open, requestedTargetId, candidates]);

  useEffect(() => {
    if (!open || !sessionId || !selectedId) {
      setPlan(null);
      return;
    }
    let cancelled = false;
    setPlan(null);
    invoke<GuiRollbackPlan>('plan_gui_session_rollback', {
      sessionId,
      messageId: selectedId,
    })
      .then((nextPlan) => {
        if (!cancelled) setPlan(nextPlan);
      })
      .catch((error) => {
        if (!cancelled) {
          setPlan(null);
          addToast({ type: 'error', message: t('gui.commandFailed', { error: formatInvokeError(error) }) });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, sessionId, selectedId, addToast, t]);

  if (!open) return null;

  const handleClose = () => {
    if (submitting) return;
    setSelectedId(null);
    setPlan(null);
    close();
  };

  const handleRewind = async () => {
    if (!sessionId || !selectedId || !plan || plan.requiresManualIntervention) return;
    setSubmitting(true);
    try {
      const original = useMessageStore.getState().messages.find(message => message.id === selectedId)?.content || '';
      await invoke('rewind_gui_session', { sessionId, messageId: selectedId });
      await loadMessages();
      window.dispatchEvent(new CustomEvent('poemai:restore-draft', { detail: { sessionId, text: original } }));
      setSelectedId(null);
      close();
      addToast({ type: 'success', message: t('gui.rewind.completed') });
    } catch (error) {
      addToast({ type: 'error', message: t('gui.commandFailed', { error: formatInvokeError(error) }) });
    } finally {
      setSubmitting(false);
    }
  };

  return createPortal(
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 10001 }}
      onClick={(event) => event.target === event.currentTarget && handleClose()}
    >
      <div className="modal-content modal-surface glass-dialog flex max-h-[min(680px,85vh)] w-full max-w-xl flex-col p-5">
        <div className="mb-4 flex items-center gap-3">
          <RotateCcw className="h-5 w-5" style={{ color: 'var(--color-accent)' }} />
          <h3 className="text-base font-semibold" style={{ color: 'var(--color-text-primary)' }}>
            {t('gui.rewind.title')}
          </h3>
          <button className="ml-auto rounded p-2" onClick={handleClose} disabled={submitting} type="button" title={t('common.close')}>
            <X className="h-5 w-5" />
          </button>
        </div>
        <p className="mb-3 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
          {t('gui.rewind.description')}
        </p>
        <div className="min-h-0 flex-1 space-y-2 overflow-y-auto">
          {candidates.length === 0 ? (
            <div className="py-8 text-center text-sm" style={{ color: 'var(--color-text-secondary)' }}>
              {t('gui.rewind.noMessages')}
            </div>
          ) : candidates.map((message, index) => (
            <button
              key={message.id}
              type="button"
              className="w-full rounded-md border p-3 text-left text-sm"
              style={{
                borderColor: selectedId === message.id ? 'var(--color-accent)' : 'var(--color-border)',
                backgroundColor: selectedId === message.id ? 'color-mix(in srgb, var(--color-accent) 12%, transparent)' : 'transparent',
                color: 'var(--color-text-primary)',
              }}
              onClick={() => {
                if (submitting) return;
                setSelectedId(message.id);
              }}
            >
              <div className="mb-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('gui.rewind.messageNumber', { number: index + 1 })}
              </div>
              <div className="line-clamp-3 whitespace-pre-wrap">{message.content}</div>
            </button>
          ))}
        </div>
        {selectedId && (
          <div
            className="mt-3 border p-3 text-sm"
            style={{
              borderColor: 'var(--color-border)',
              backgroundColor: 'color-mix(in srgb, var(--color-bg-secondary) 55%, transparent)',
              color: 'var(--color-text-secondary)',
            }}
          >
            {!plan ? (
              <div className="flex items-center gap-2">
                <Loader2 className="h-4 w-4 animate-spin" />
                <span>{t('gui.rewind.running')}</span>
              </div>
            ) : (
              <div className="space-y-1">
                <div>{t('gui.rewind.messageCount', { count: plan.removedMessageCount })}</div>
                <div>{t('gui.rewind.filesToRestore', { count: plan.restorableFileCount })}</div>
              </div>
            )}
          </div>
        )}
        {plan && plan.warnings.length > 0 && (
          <div
            className="mt-3 space-y-2 border p-3 text-sm"
            style={{
              borderColor: 'color-mix(in srgb, var(--color-danger) 55%, var(--color-border))',
              backgroundColor: 'color-mix(in srgb, var(--color-danger) 10%, transparent)',
              color: 'var(--color-danger)',
            }}
          >
            <div className="flex items-center gap-2 font-semibold">
              <AlertTriangle className="h-4 w-4 shrink-0" />
              <span>{t('gui.rewind.manualIntervention')}</span>
            </div>
            {plan.warnings.map((warning, index) => (
              <div key={`${warning.toolName}-${warning.resource}-${index}`} className="border-l-2 pl-3">
                <div className="font-medium">
                  [{warning.reversibility}] {warning.toolName} · {warning.resource}
                </div>
                <div>{warning.reason}</div>
                <div>{t('gui.rewind.manualAction')}: {warning.manualAction}</div>
              </div>
            ))}
          </div>
        )}
        <div className="mt-4 flex gap-2">
          <button type="button" className="glass-button flex-1 rounded-md px-4 py-2" onClick={handleClose} disabled={submitting}>
            {t('common.cancel')}
          </button>
          <button
            type="button"
            className="flex-1 rounded-md px-4 py-2 disabled:opacity-50"
            style={{ backgroundColor: 'var(--color-danger)', color: 'white' }}
            disabled={!selectedId || !plan || plan.requiresManualIntervention || submitting}
            onClick={handleRewind}
          >
            {submitting ? t('gui.rewind.running') : t('gui.rewind.confirm')}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
