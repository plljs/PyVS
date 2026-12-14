import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../../i18n';
import { useSessionStore } from '../../stores/useSessionStore';
import { useConfigStore } from '../../stores/useConfigStore';
import { formatInvokeError } from '../../utils/errors';

type Scope = 'workspace' | 'session' | 'user' | 'agent';
const scopes: Scope[] = ['workspace', 'session', 'user', 'agent'];
interface MemoryEntry {
  id: string; thread_id: string; key: string; value: string; scope: string;
  updated_at: number; expires_at?: number | null;
}

function Records({ sessionId, workspace }: { sessionId: string; workspace: string }) {
  const { t } = useI18n();
  const [rows, setRows] = useState<MemoryEntry[]>([]);
  const [key, setKey] = useState('');
  const [value, setValue] = useState('');
  const [scope, setScope] = useState<Scope>('workspace');
  const [ttl, setTtl] = useState('');
  const [filter, setFilter] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [pendingDelete, setPendingDelete] = useState<MemoryEntry | null>(null);
  const [reason, setReason] = useState('');
  const [importText, setImportText] = useState('');
  const [importPolicy, setImportPolicy] = useState('same_workspace_only');
  const pending = useRef(false);
  const alive = useRef(true);
  const context = { sessionId, workingDirectory: workspace };
  const read = async () => {
    const entries = await invoke<MemoryEntry[]>('list_memories', context);
    if (alive.current) setRows(entries);
  };
  const run = async (action: () => Promise<void>) => {
    if (pending.current || !alive.current) return;
    pending.current = true; setBusy(true); setError('');
    try { await action(); }
    catch (failure) { if (alive.current) setError(formatInvokeError(failure)); }
    finally { pending.current = false; if (alive.current) setBusy(false); }
  };
  useEffect(() => {
    alive.current = true; void run(read);
    return () => { alive.current = false; };
  }, [sessionId, workspace]);

  const save = () => run(async () => {
    const seconds = ttl.trim() ? Number(ttl) : null;
    if (seconds !== null && (!Number.isSafeInteger(seconds) || seconds <= 0)) throw new Error(t('memory.records.invalidTtl'));
    await invoke('put_memory', { ...context, key: key.trim(), value, scope, ttlSeconds: seconds });
    if (!alive.current) return;
    setKey(''); setValue(''); setTtl(''); await read();
  });
  const remove = () => run(async () => {
    if (!pendingDelete || !reason.trim()) return;
    await invoke('delete_memory', { ...context, entryId: pendingDelete.id, key: pendingDelete.key, reason: reason.trim() });
    if (!alive.current) return;
    setPendingDelete(null); setReason(''); await read();
  });
  const exportBundle = () => run(async () => {
    const bundle = await invoke<unknown>('export_memories', context);
    if (!alive.current) return;
    const url = URL.createObjectURL(new Blob([JSON.stringify(bundle, null, 2)], { type: 'application/json' }));
    const link = document.createElement('a'); link.href = url; link.download = 'poem-memory.json';
    document.body.appendChild(link); link.click(); link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  });
  const importBundle = () => run(async () => {
    const bundle: unknown = JSON.parse(importText);
    await invoke('import_memories', { ...context, bundle, policy: importPolicy });
    if (!alive.current) return;
    setImportText(''); await read();
  });
  const visible = rows.filter(row => `${row.key}\n${row.value}`.toLocaleLowerCase().includes(filter.toLocaleLowerCase()));

  return <section className="space-y-3 rounded-xl border p-4 themed-border" aria-busy={busy}>
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h3 className="font-medium">{t('memory.records.title')}</h3>
      <div className="flex gap-2"><button type="button" className="theme-button" disabled={busy} onClick={() => void run(read)}>{t('common.refresh')}</button><button type="button" className="theme-button" disabled={busy} onClick={() => void exportBundle()}>{t('memory.records.export')}</button></div>
    </div>
    {error && <p role="alert" className="break-words text-sm text-red-500">{error}</p>}
    <input className="themed-input w-full" aria-label={t('memory.records.search')} placeholder={t('memory.records.search')} value={filter} onChange={event => setFilter(event.target.value)} />
    <div className="max-h-80 space-y-2 overflow-y-auto">
      {!visible.length && !busy && <p className="text-sm themed-text-secondary">{t('memory.records.empty')}</p>}
      {visible.map(row => <article key={row.id} className="space-y-2 rounded border p-3 themed-border">
        <div className="flex items-center justify-between gap-2"><strong className="break-all text-sm">{row.key}</strong><span className="text-xs themed-text-secondary">{row.scope}</span></div>
        <p className="whitespace-pre-wrap break-words text-sm">{row.value}</p>
        <div className="flex gap-2">
          {row.thread_id === sessionId && scopes.includes(row.scope as Scope) && <button type="button" className="theme-button" disabled={busy} onClick={() => { setKey(row.key); setValue(row.value); setScope(row.scope as Scope); setTtl(row.expires_at ? String(Math.max(1, row.expires_at - Math.floor(Date.now() / 1000))) : ''); }}>{t('memory.records.edit')}</button>}
          <button type="button" className="theme-button" disabled={busy} onClick={() => { setPendingDelete(row); setReason(''); }}>{t('memory.records.delete')}</button>
        </div>
      </article>)}
    </div>
    {pendingDelete && <div className="space-y-2 rounded border p-3 themed-border">
      <p className="break-all text-sm">{t('memory.records.deleteConfirm', { key: pendingDelete.key })}</p>
      <input aria-label={t('memory.records.reason')} className="themed-input w-full" placeholder={t('memory.records.reason')} value={reason} disabled={busy} onChange={event => setReason(event.target.value)} />
      <div className="flex gap-2"><button type="button" disabled={busy || !reason.trim()} className="theme-button" onClick={() => void remove()}>{t('memory.records.delete')}</button><button type="button" className="theme-button" disabled={busy} onClick={() => setPendingDelete(null)}>{t('memory.records.cancel')}</button></div>
    </div>}
    <fieldset className="space-y-2" disabled={busy}>
      <legend className="text-sm font-medium">{t('memory.records.add')}</legend>
      <input aria-label={t('memory.records.key')} className="themed-input w-full" placeholder={t('memory.records.key')} value={key} onChange={event => setKey(event.target.value)} />
      <textarea aria-label={t('memory.records.value')} className="themed-input w-full" placeholder={t('memory.records.value')} rows={3} value={value} onChange={event => setValue(event.target.value)} />
      <div className="flex flex-wrap gap-2"><select className="themed-input" aria-label={t('memory.records.scope')} value={scope} onChange={event => setScope(event.target.value as Scope)}>{scopes.map(item => <option key={item} value={item}>{t(`memory.records.scope.${item}`)}</option>)}</select><input type="number" min={1} step={1} className="themed-input" aria-label={t('memory.records.ttl')} placeholder={t('memory.records.ttl')} value={ttl} onChange={event => setTtl(event.target.value)} /><button type="button" className="theme-button" disabled={!key.trim() || !value.trim()} onClick={() => void save()}>{t('memory.records.save')}</button></div>
    </fieldset>
    <details className="space-y-2"><summary className="cursor-pointer text-sm">{t('memory.records.import')}</summary>
      <input type="file" accept=".json,application/json" aria-label={t('memory.records.import')} disabled={busy} onChange={event => { const file = event.target.files?.[0]; event.target.value = ''; if (file) void run(async () => { if (file.size > 16 * 1024 * 1024) throw new Error(t('memory.records.tooLarge')); const text = await file.text(); if (alive.current) setImportText(text); }); }} />
      <select className="themed-input w-full" aria-label={t('memory.records.importPolicy')} value={importPolicy} disabled={busy} onChange={event => setImportPolicy(event.target.value)}><option value="same_workspace_only">{t('memory.records.sameWorkspace')}</option><option value="remap_to_current_workspace">{t('memory.records.remapWorkspace')}</option></select>
      <button type="button" className="theme-button" disabled={busy || !importText} onClick={() => void importBundle()}>{t('memory.records.import')}</button>
    </details>
  </section>;
}

export function MemoryRecords() {
  const session = useSessionStore(state => state.currentSession);
  const fallback = useConfigStore(state => state.config?.working_directory);
  const workspace = session?.working_directory || fallback;
  return session && workspace ? <Records key={`${session.id}\0${workspace}`} sessionId={session.id} workspace={workspace} /> : null;
}
