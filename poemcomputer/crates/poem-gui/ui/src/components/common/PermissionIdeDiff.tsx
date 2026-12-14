import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';

interface Status { connected: boolean; ideName: string | null; hasOpenDiffTool: boolean; hasCloseTabTool: boolean; tabName: string | null }

/** A preview never resolves approval; the permission queue owns that decision. */
export function PermissionIdeDiff({ requestId, disabled }: { requestId: string; disabled: boolean }) {
  const { t } = useI18n();
  const [status, setStatus] = useState<Status | null>(null);
  const [tab, setTab] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true), pending = useRef(false);
  const run = async (action: () => Promise<void>) => {
    if (!alive.current || pending.current || disabled) return;
    pending.current = true; setBusy(true); setError('');
    try { await action(); }
    catch (failure) { if (alive.current) setError(formatInvokeError(failure)); }
    finally { pending.current = false; if (alive.current) setBusy(false); }
  };
  const refresh = async () => {
    const next = await invoke<Status>('get_ide_diff_status', { permissionRequestId: requestId });
    if (alive.current) { setStatus(next); setTab(next.tabName); }
  };
  useEffect(() => { alive.current = true; void run(refresh); return () => { alive.current = false; }; }, [requestId]);
  const toggle = () => run(async () => {
    if (tab) {
      await invoke('close_ide_diff_tab', { permissionRequestId: requestId });
      if (alive.current) setTab(null);
    } else {
      const opened = await invoke<{ tabName: string }>('open_ide_diff', { request: { permissionRequestId: requestId } });
      if (alive.current) setTab(opened.tabName);
    }
  });
  const available = status?.connected && status.hasOpenDiffTool && status.hasCloseTabTool;
  return <div className="mt-3 space-y-2 text-xs">
    <p className="themed-text-secondary">{available ? t('permission.idePreviewOnly', { ide: status.ideName || 'IDE' }) : t('permission.ideUnavailable')}</p>
    <div className="flex gap-2">
      <button type="button" className="theme-button" disabled={disabled || busy || (!tab && !available)} onClick={() => void toggle()}>{t(tab ? 'permission.ideClose' : 'permission.ideOpen')}</button>
      <button type="button" className="theme-button" disabled={disabled || busy} onClick={() => void run(refresh)}>{t('common.refresh')}</button>
    </div>
    {tab && <p className="break-all themed-text-secondary">{tab}</p>}
    {error && <p role="alert" className="break-words text-red-500">{error}</p>}
  </div>;
}
