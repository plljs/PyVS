import { useEffect, useState, useSyncExternalStore } from 'react';
import { X } from 'lucide-react';
import { PluginFrame } from './PluginFrame';
import { loadPluginCatalog } from '../../utils/pluginCatalog';
import {
  installedPluginDialogs,
  installedPluginSettingsTabs,
  setInstalledPluginContributions,
  subscribeInstalledPlugins,
  type InstalledPluginSettingsTab,
} from '../../plugins/registry';
import { useUIStore } from '../../stores/useUIStore';

/** Keeps the registry in step with the plugin catalog (install, enable, disable, remove). */
export function useInstalledPluginContributions(): void {
  useEffect(() => {
    let active = true;
    const refresh = () => {
      void loadPluginCatalog()
        .then(catalog => { if (active) setInstalledPluginContributions(catalog.items); })
        .catch(() => { if (active) setInstalledPluginContributions([]); });
    };
    refresh();
    window.addEventListener('poem-plugin-catalog-changed', refresh);
    return () => { active = false; window.removeEventListener('poem-plugin-catalog-changed', refresh); };
  }, []);
}

export function useInstalledSettingsTabs(): InstalledPluginSettingsTab[] {
  return useSyncExternalStore(subscribeInstalledPlugins, installedPluginSettingsTabs, installedPluginSettingsTabs);
}

/** The plugin's own HTML page, shown as a settings tab. */
export function InstalledPluginSettingsPage({ pluginId }: { pluginId: string }) {
  return (
    <div className="flex min-h-[420px] flex-col">
      <PluginFrame pluginId={pluginId} placement="settings" onChat={() => undefined} />
    </div>
  );
}

/**
 * Global dialog hosts. The plugin's HTML page is the dialog body and chooses what to show from its
 * `placement`. It is opened by the host when a tool result of that plugin carries its `marker`
 * (see `notifyInstalledPluginToolResult`), and closes itself through the host's close button.
 */
export function InstalledPluginDialogs() {
  const dialogs = useSyncExternalStore(subscribeInstalledPlugins, installedPluginDialogs, installedPluginDialogs);
  const open = useUIStore(state => state.pluginDialog);
  const close = useUIStore(state => state.closePluginDialog);
  const [, force] = useState(0);
  useEffect(() => subscribeInstalledPlugins(() => force(n => n + 1)), []);
  if (!open) return null;
  const dialog = dialogs.find(item => item.pluginId === open.pluginId);
  if (!dialog) return null;
  return (
    <div className="fixed inset-0 flex items-center justify-center p-4 modal-overlay" style={{ zIndex: 10002 }} role="dialog" aria-modal="true" aria-label={dialog.title}>
      <div className="modal-content glass-dialog flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-xl">
        <div className="flex items-center justify-between border-b px-4 py-2" style={{ borderColor: 'var(--color-border)' }}>
          <h3 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{dialog.title}</h3>
          <button type="button" className="ui-icon-button" aria-label="Close" onClick={close}><X size={16} /></button>
        </div>
        <div className="min-h-[320px] flex-1 overflow-auto">
          <PluginFrame pluginId={dialog.pluginId} placement="dialog" onChat={() => undefined} />
        </div>
      </div>
    </div>
  );
}
