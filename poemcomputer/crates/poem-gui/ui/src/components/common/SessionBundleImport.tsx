import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../../i18n';
import { useSessionStore, type Session } from '../../stores/useSessionStore';
import { usePanelStore } from '../../stores/usePanelStore';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError } from '../../utils/errors';

export function SessionBundleImport({ workspace, disabled, onBusyChange, onComplete }: {
  workspace: string; disabled: boolean; onBusyChange: (busy: boolean) => void; onComplete: () => void;
}) {
  const { t } = useI18n();
  const [bundle, setBundle] = useState<{ id: string; content: string } | null>(null);
  const [replace, setReplace] = useState(false);
  const [error, setError] = useState('');
  const pending = useRef(false), alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const run = async (action: () => Promise<void>) => {
    if (pending.current || !alive.current || disabled) return;
    pending.current = true; onBusyChange(true); setError('');
    try { await action(); }
    catch (failure) { if (alive.current) setError(formatInvokeError(failure)); }
    finally { pending.current = false; if (alive.current) onBusyChange(false); }
  };
  const importBundle = () => run(async () => {
    if (!bundle) return;
    const origin = useSessionStore.getState().currentSession?.id;
    const session = await invoke<Session>('import_session_bundle', { content: bundle.content, workingDirectory: workspace, replaceExisting: replace });
    // A committed import invalidates old panels even if this dialog unmounted.
    usePanelStore.getState().clearPanelsForSession(session.id);
    useSessionStore.getState().rememberSession(session);
    await useSessionStore.getState().refreshSessions();
    if (!alive.current) return;
    if (origin === useSessionStore.getState().currentSession?.id) await usePanelStore.getState().openSession(session.id);
    useUIStore.getState().addToast({ type: 'success', message: t('sessionBundle.imported') });
    onComplete();
  });
  return <details className="mt-4 space-y-3 border-t pt-4 themed-border">
    <summary className="cursor-pointer text-sm font-medium">{t('sessionBundle.import')}</summary>
    <p className="break-all text-xs themed-text-secondary">{t('sessionBundle.workspace', { workspace })}</p>
    <input type="file" accept=".json,application/json" aria-label={t('sessionBundle.import')} disabled={disabled} onChange={event => {
      const file = event.target.files?.[0]; event.target.value = '';
      if (file) void run(async () => {
        setBundle(null); setReplace(false);
        if (file.size > 32 * 1024 * 1024) throw new Error(t('sessionBundle.tooLarge'));
        const content = await file.text(); const parsed: unknown = JSON.parse(content);
        if (!parsed || typeof parsed !== 'object' || !('bundle' in parsed)) throw new Error(t('sessionBundle.invalid'));
        const value = (parsed as { bundle?: { sessionId?: unknown } }).bundle;
        if (!value || typeof value.sessionId !== 'string' || !value.sessionId) throw new Error(t('sessionBundle.invalid'));
        if (alive.current) { setBundle({ id: value.sessionId, content }); setReplace(false); }
      });
    }} />
    {bundle && <p className="break-all text-sm">{t('sessionBundle.identity', { id: bundle.id })}</p>}
    <label className="flex gap-2 text-xs"><input type="checkbox" checked={replace} disabled={disabled} onChange={event => setReplace(event.target.checked)} />{t('sessionBundle.replaceWarning')}</label>
    {error && <p role="alert" className="break-words text-sm text-red-500">{error}</p>}
    <button type="button" className="theme-button w-full" disabled={disabled || !bundle || !workspace} onClick={() => void importBundle()}>{t('sessionBundle.import')}</button>
  </details>;
}
