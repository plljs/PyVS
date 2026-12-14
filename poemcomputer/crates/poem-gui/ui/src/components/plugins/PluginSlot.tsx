import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { Code2, Download, FlaskConical, FolderOpen, Globe, Key, Keyboard, Loader2, MessageSquare, Palette, Plug, Plus, RefreshCw, Search, Settings, Sparkles, Upload } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { installedPluginSlots, slotLabel, subscribeInstalledPlugins, type InstalledPluginSlot, type PluginSlotName } from '../../plugins/registry';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError } from '../../utils/errors';

const ICONS = {
  download: Download, upload: Upload, plus: Plus, refresh: RefreshCw, settings: Settings, plug: Plug, search: Search, folder: FolderOpen,
  sparkles: Sparkles, code: Code2, palette: Palette, flask: FlaskConical, message: MessageSquare, keyboard: Keyboard, globe: Globe, key: Key,
} as const;

const SMALL_ICON = new Set<PluginSlotName>(['sidebar.toolbar', 'input.toolbar', 'message.actions']);
const ICON_CLASS: Partial<Record<PluginSlotName, string>> = {
  'sidebar.toolbar': 'ui-icon-button !h-8 !w-full',
  'input.toolbar': 'interactive-icon flex h-8 w-8 items-center justify-center rounded-md transition-fast',
};

/** Each container renders its buttons in the host's own style, so plugin buttons look native. */
type Variant = 'text' | 'icon' | 'rail-item';
const VARIANTS: Record<PluginSlotName, Variant> = {
  'settings.api.sidebar.footer': 'text',
  'rail.products': 'rail-item',
  'rail.footer': 'icon',
  'sidebar.toolbar': 'icon',
  'sidebar.footer': 'text',
  'input.toolbar': 'icon',
  'message.actions': 'icon',
  'settings.nav.footer': 'text',
};

/**
 * Wakes a plugin process (`slotRequest`) and follows the status it publishes until it finishes.
 * Shared by slot buttons and plugin `/` commands.
 */
export async function requestPlugin(
  pluginId: string,
  slotId: string,
  context: Record<string, unknown> | null,
  handlers: { onStatus?: (text: string) => void; onDone?: (text: string) => void; onError?: (text: string) => void },
  signal?: AbortSignal,
): Promise<void> {
  const token = await invoke<number>('plugin_slot_request', { pluginId, slotId, context });
  for (let i = 0; i < 400; i += 1) {
    await new Promise(resolve => setTimeout(resolve, 1000));
    if (signal?.aborted) return;
    const status = await invoke<{ state?: string; message?: string; updatedAt?: number } | null>('plugin_slot_status', { pluginId });
    if (!status || (status.updatedAt ?? 0) < token) continue;
    handlers.onStatus?.(status.message || '');
    if (status.state === 'done') { handlers.onDone?.(status.message || ''); return; }
    if (status.state === 'error') { handlers.onError?.(status.message || ''); return; }
  }
  handlers.onError?.('The plugin did not report a result in time.');
}

/** Runs a plugin-process `/` command: slot id is `cmd:<name>`, context carries session and arguments. */
export async function runPluginCommand(pluginId: string, name: string, sessionId: string, args: string): Promise<void> {
  const { addToast } = useUIStore.getState();
  try {
    await requestPlugin(pluginId, `cmd:${name}`, { sessionId, args }, {
      onDone: text => { if (text) addToast({ type: 'info', message: text, duration: 10000 }); },
      onError: text => addToast({ type: 'error', message: text || 'Failed' }),
    });
  } catch (error) {
    addToast({ type: 'error', message: formatInvokeError(error) });
  }
}

/**
 * A host container that installed plugins may put components into (declared in the plugin
 * manifest as `ui.slots`). Renders nothing when no enabled plugin contributes to `name`.
 */
export function PluginSlot({ name, onDone, className, style, context }: { name: PluginSlotName; onDone?: () => void; className?: string; style?: React.CSSProperties; context?: Record<string, string | number | boolean | null | undefined> }) {
  const all = useSyncExternalStore(subscribeInstalledPlugins, installedPluginSlots, installedPluginSlots);
  const slots = useMemo(() => all.filter(s => s.slot === name).sort((a, b) => a.order - b.order), [all, name]);
  const locale = useConfigStore(s => s.config?.language) || 'en';
  const addToast = useUIStore(s => s.addToast);
  const [busy, setBusy] = useState('');
  const [message, setMessage] = useState('');
  const aborter = useRef<AbortController | null>(null);
  useEffect(() => () => aborter.current?.abort(), []);
  if (!slots.length) return null;

  const run = async (slot: InstalledPluginSlot) => {
    const key = `${slot.pluginId}:${slot.id}`;
    // Navigation-type actions are handled by the host; only plugin-request wakes the plugin process.
    const action = slot.action;
    if (action.type === 'open-dialog') { useUIStore.getState().openPluginDialog(slot.pluginId); return; }
    if (action.type === 'open-page') { window.dispatchEvent(new CustomEvent('poem-plugin-navigate', { detail: { pluginId: slot.pluginId, route: slot.route ?? `plugin:${slot.pluginId}` } })); return; }
    if (action.type === 'open-external') { void invoke('open_web_link', { url: action.url }).catch(error => addToast({ type: 'error', message: formatInvokeError(error) })); return; }
    if (action.type === 'open-settings') { useUIStore.getState().openSettings(action.tab as never); return; }
    setBusy(key); setMessage('…');
    try {
      aborter.current?.abort();
      aborter.current = new AbortController();
      await requestPlugin(slot.pluginId, slot.id, context ?? null, {
        onStatus: text => setMessage(text),
        onDone: text => { onDone?.(); addToast({ type: 'success', message: text || 'OK' }); },
        onError: text => addToast({ type: 'error', message: text || 'Failed' }),
      }, aborter.current.signal);
    } catch (error) {
      setMessage(formatInvokeError(error));
    } finally {
      setBusy('');
    }
  };

  return (
    <div className={className} style={style}>
      {slots.map(slot => {
        const key = `${slot.pluginId}:${slot.id}`;
        const Icon = slot.icon && Object.prototype.hasOwnProperty.call(ICONS, slot.icon) ? ICONS[slot.icon as keyof typeof ICONS] : Plug;
        // Never leave a button without an accessible name, even if the plugin gave an empty label.
        const label = slotLabel(slot.label, locale) || slot.pluginName;
        const spinning = busy === key;
        const variant = VARIANTS[name];
        const small = variant === 'text' || SMALL_ICON.has(name);
        const glyph = spinning ? <Loader2 className={`${small ? 'h-4 w-4' : 'product-rail-icon'} animate-spin`} /> : <Icon className={small ? 'h-4 w-4' : 'product-rail-icon'} />;
        if (variant === 'rail-item') {
          return <button key={key} type="button" disabled={!!busy} title={`${label} · ${slot.pluginName}`} onClick={() => void run(slot)} className="product-rail-item">{glyph}<span>{label}</span></button>;
        }
        if (variant === 'icon') {
          return <button key={key} type="button" disabled={!!busy} aria-busy={spinning || undefined} title={label} aria-label={label} onClick={() => void run(slot)} className={ICON_CLASS[name] ?? 'ui-icon-button'} style={name === 'input.toolbar' ? { color: 'var(--color-text-secondary)' } : undefined}>{glyph}</button>;
        }
        return (
          <button key={key} type="button" disabled={!!busy} title={slot.pluginName} onClick={() => void run(slot)}
            className="flex items-center gap-1.5 text-sm font-medium transition-fast disabled:opacity-60" style={{ color: 'var(--color-text-primary)' }}>
            {glyph} {label}
          </button>
        );
      })}
      {message && VARIANTS[name] === 'text' && <p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{message}</p>}
    </div>
  );
}
