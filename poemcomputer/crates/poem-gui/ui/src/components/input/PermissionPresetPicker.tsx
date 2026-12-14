import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { invoke } from '@tauri-apps/api/core';
import { useSessionStore } from '../../stores/useSessionStore';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Check, ChevronDown, Shield } from 'lucide-react';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { applyPermissionPreset, applySessionPermissionPreset, clearSessionPermissionPreset, getSessionPermissionState, fallbackPresets, listPermissionPresets, presetDisplay, type PermissionPresetDefinition } from '../../services/permissionPresets';
export function PermissionPresetPicker() {
  useLocaleRefresh();
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const configLoaded = useConfigStore(state => Boolean(state.config));
  const workspace = useConfigStore(state => state.config?.working_directory || '');
  const saving = useConfigStore(state => state.saving);
  const sessionId = useSessionStore(state => state.currentSession?.id);
  const [presets, setPresets] = useState<PermissionPresetDefinition[]>(fallbackPresets);
  const [activePreset, setActivePreset] = useState<string | null>(null);
  // session = 仅本会话的临时覆盖；global = 设置页的全局默认。
  const [scope, setScope] = useState<'session' | 'global'>('global');
  const selected = presets.find(item => item.id === activePreset);
  const selectedDisplay = selected ? presetDisplay(selected) : null;
  // 同一时刻只保留最新一次读取的结果，避免快速切换会话/工作区时旧结果覆盖新结果。
  const revision = useRef(0);

  const refresh = useCallback(async () => {
    const current = ++revision.current;
    const [list, state, legacy] = await Promise.all([
      listPermissionPresets(),
      getSessionPermissionState(sessionId),
      invoke<string | null>('get_permission_preset', { sessionId }).catch(() => null),
    ]);
    if (current !== revision.current) return;
    setPresets(list);
    setActivePreset(state ? state.preset : legacy);
    setScope(state?.scope === 'session' ? 'session' : 'global');
  }, [sessionId]);

  // 档位只取决于会话所在的工作区，因此只在会话或工作区变化时读取；
  // 不再随整个 config 对象的每次变化重复读取。
  useEffect(() => {
    void refresh();
    return () => { revision.current++; };
  }, [refresh, workspace]);

  // 手机端或设置页改了预设/档位：重新读取（权限本身每次请求都从磁盘读，这里只是让界面跟上）。
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen('permission-preset-changed', () => { void refresh(); })
      .then(fn => { if (disposed) fn(); else unlisten = fn; });
    // 设置页保存了预设定义（改名/增删）：同一窗口内用 DOM 事件通知，不必走后端。
    const onUpdated = () => { void refresh(); };
    window.addEventListener('permission-presets-updated', onUpdated);
    return () => { disposed = true; unlisten?.(); window.removeEventListener('permission-presets-updated', onUpdated); };
  }, [refresh]);

  useEffect(() => {
    if (!open) return;
    const close = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
    const escape = (event: KeyboardEvent) => { if (event.key === 'Escape') setOpen(false); };
    document.addEventListener('pointerdown', close); document.addEventListener('keydown', escape);
    return () => { document.removeEventListener('pointerdown', close); document.removeEventListener('keydown', escape); };
  }, [open]);

  const select = async (preset: string) => {
    if (pending || saving) return;
    setPending(true);
    try {
      // 有会话时只改当前会话（会话级覆盖）；没有会话（新建前）才退回全局默认。
      if (sessionId) await applySessionPermissionPreset(preset, sessionId);
      else await applyPermissionPreset(preset, sessionId);
      await refresh(); setOpen(false);
    }
    catch (error) { useUIStore.getState().addToast({ type: 'error', message: translateCurrent("ui.text.fa5a7f6a1a92", { p0: formatInvokeError(error) }) }); }
    finally { setPending(false); }
  };
  const restoreDefault = async () => {
    if (pending || saving || !sessionId) return;
    setPending(true);
    try { await clearSessionPermissionPreset(sessionId); await refresh(); setOpen(false); }
    catch (error) { useUIStore.getState().addToast({ type: 'error', message: translateCurrent("ui.text.fa5a7f6a1a92", { p0: formatInvokeError(error) }) }); }
    finally { setPending(false); }
  };
  const isFullAccess = selected?.level === 'full_access';
  const sessionScoped = scope === 'session' && Boolean(sessionId);
  return <div className="permission-preset-picker relative shrink-0" ref={root}>
    <button type="button" aria-label={translateCurrent("ui.text.81e7d1f4fde1")} aria-haspopup="menu" aria-expanded={open} disabled={!configLoaded || pending || saving} onClick={() => setOpen(!open)} className="flex h-8 items-center gap-1 rounded-md px-2 text-xs transition-fast disabled:opacity-50" style={{ color: isFullAccess ? 'var(--color-warning)' : 'var(--color-text-secondary)' }}><Shield size={14} /><span>{pending ? translateCurrent("ui.text.ad0196c88aaf") : selectedDisplay?.name || translateCurrent("ui.text.753681c48f08")}</span>{sessionScoped && !pending && <span className="rounded px-1 text-[10px] opacity-70" style={{ border: '1px solid var(--color-border)' }} title={translateCurrent('permission.scope.sessionHint')}>{translateCurrent('permission.scope.session')}</span>}<ChevronDown size={12} /></button>
    {open && <div role="menu" aria-label={translateCurrent("ui.text.194bd8b2c140")} className="composer-popover glass-surface absolute bottom-full left-0 mb-2 w-[300px] max-w-[calc(100vw-32px)] max-h-[60vh] overflow-y-auto rounded-xl p-1 shadow-dropdown">{presets.map(item => { const display = presetDisplay(item); return <button type="button" role="menuitemradio" aria-checked={selected?.id === item.id} key={item.id} disabled={pending || saving} onClick={() => void select(item.id)} className="flex w-full items-start gap-2 rounded-lg p-3 text-left hover:bg-black/5 dark:hover:bg-white/5 disabled:opacity-50"><Shield size={16} className="mt-0.5 shrink-0" /><div className="min-w-0 flex-1"><div className="truncate text-sm font-medium">{display.name}</div>{display.description && <p className="mt-1 text-xs opacity-70">{display.description}</p>}</div>{selected?.id === item.id && <Check size={16} />}</button>; })}{sessionScoped && <button type="button" disabled={pending || saving} onClick={() => void restoreDefault()} className="w-full rounded-lg px-3 py-2 text-left text-xs hover:bg-black/5 dark:hover:bg-white/5 disabled:opacity-50">{translateCurrent('permission.scope.restoreDefault')}</button>}<p className="border-t border-[var(--color-border)] px-3 py-2 text-xs opacity-65">{translateCurrent("ui.text.9ad02bcd3198")}</p></div>}
  </div>;
}
