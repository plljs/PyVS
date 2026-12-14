import { currentLocale } from '../../i18n';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useSessionStore } from '../../stores/useSessionStore';

type EventData = { label?: string; timestamp?: string; log_content?: string; memcube_name?: string; memcube_log_content?: { operation?: string; memory_id?: string; content?: string | null; original_content?: string | null }[] };
type EventRow = [number, EventData];
const PAGE_SIZE = 50;

function EventPages({ sessionId }: { sessionId: string }) {
  useLocaleRefresh();
  const [rows, setRows] = useState<EventRow[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [end, setEnd] = useState(false);
  const pending = useRef(false);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  async function load(reset: boolean) {
    if (pending.current) return;
    pending.current = true; setBusy(true); setError('');
    try {
      const after = reset ? 0 : (rows[rows.length - 1]?.[0] ?? 0);
      const page = await invoke<EventRow[]>('list_memory_events', { after, limit: PAGE_SIZE, sessionId });
      if (!alive.current) return;
      setRows(previous => {
        const unique = new Map<number, EventData>(reset ? [] : previous);
        for (const [sequence, event] of page) unique.set(sequence, event);
        return [...unique].sort((a, b) => a[0] - b[0]);
      });
      setEnd(page.length < PAGE_SIZE);
    } catch (failure) {
      if (alive.current) setError(String(failure));
    } finally {
      pending.current = false;
      if (alive.current) setBusy(false);
    }
  }
  return <div className="space-y-3 rounded-xl border p-4" style={{ borderColor: 'var(--color-border)' }}>
    <div className="flex items-center justify-between gap-3"><h3>{translateCurrent("ui.text.8715d5028682")}<SettingsHelpIcon helpId="MemoryEventLog:section0" /></h3><SettingsFieldHelp helpId="MemoryEventLog:action0" choice><button type="button" disabled={busy} onClick={() => void load(true)} className="theme-button">{busy ? translateCurrent("ui.text.86b6d0d63062") : translateCurrent("ui.text.19b94c47625e")}</button></SettingsFieldHelp></div>
    <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.7fd3564bb1a3")}</p>
    {error && <p role="alert" className="text-sm" style={{ color: 'var(--color-error)' }}>{error}</p>}
    <div className="max-h-96 space-y-2 overflow-y-auto" aria-busy={busy}>
      {rows.map(([sequence, event]) => <details key={sequence} className="rounded-lg p-3" style={{ background: 'var(--color-bg-secondary)' }}>
        <summary className="cursor-pointer text-sm">{event.log_content || event.label || translateCurrent("ui.text.81400e4d6913")} <span style={{ color: 'var(--color-text-secondary)' }}>{event.timestamp ? new Date(event.timestamp).toLocaleString(currentLocale()) : ''}</span></summary>
        <div className="mt-2 space-y-3 text-sm">{event.memcube_log_content?.map((change, index) => <div key={`${change.memory_id}-${index}`}>
          <p className="break-all font-mono">{change.operation} · {change.memory_id}</p>
          {change.original_content != null && <div><span style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.1dedf4a92ad5")}</span><pre className="whitespace-pre-wrap break-words">{change.original_content}</pre></div>}
          {change.content != null && <div><span style={{ color: 'var(--color-text-secondary)' }}>{translateCurrent("ui.text.8d6d51f14a6e")}</span><pre className="whitespace-pre-wrap break-words">{change.content}</pre></div>}
        </div>)}</div>
      </details>)}
    </div>
    {rows.length > 0 && !end && <SettingsFieldHelp helpId="MemoryEventLog:action1" choice><button type="button" disabled={busy} onClick={() => void load(false)} className="theme-button">{translateCurrent("ui.text.af90a08fec8e")}</button></SettingsFieldHelp>}
    {end && <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{rows.length ? translateCurrent("ui.text.fc9b60db7c32") : translateCurrent("ui.text.7ae2c83d01ac")}</p>}
  </div>;
}

export function MemoryEventLog() {
  useLocaleRefresh();
  const session = useSessionStore(state => state.currentSession);
  return session ? <EventPages key={session.id} sessionId={session.id} /> : <p className="text-sm">{translateCurrent("ui.text.3c0973c9ad05")}</p>;
}
