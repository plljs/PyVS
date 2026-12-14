import type {InstalledExtension} from './pluginCatalog';
import {useUIStore} from '../stores/useUIStore';
/** Where a plugin's own page is allowed to appear. `settings-only` plugins live in Settings. */
export type PluginPlacement = 'main' | 'settings';
export function pluginPlacement(item:InstalledExtension): PluginPlacement {
  return item.ui?.navigation === 'settings-only' ? 'settings' : 'main';
}
/** The settings tab id of a plugin that declares one, else `undefined`. */
export function pluginSettingsTabId(item:InstalledExtension): string | undefined {
  const tab = item.ui?.settingsTab as {id?:unknown} | undefined;
  return typeof tab?.id === 'string' && tab.id ? tab.id : undefined;
}
/** Plugins whose page may take over the main workspace (never `settings-only` ones). */
export function pagePlugins(items:InstalledExtension[]) {
  return items.filter(item=>item.enabled && item.status !== 'invalid' && pluginPlacement(item)==='main' && typeof item.ui?.route==='string' && !!item.ui.route.trim());
}
/** True when the plugin has a page the user can open from somewhere (main area or Settings). */
export function hasOpenablePage(item:InstalledExtension) {
  return !!item.ui?.route && (pluginPlacement(item)==='main' || !!pluginSettingsTabId(item));
}
/**
 * Opens the plugin's page where it belongs: a `settings-only` plugin opens its Settings tab (the
 * Settings dialog is shown in place, the main workspace is left alone); everything else navigates
 * to its main page as before.
 */
export function openPluginPage(item:InstalledExtension, openSettings:(tab:string)=>void = tab=>useUIStore.getState().openSettings(tab as never)) {
  if (pluginPlacement(item)==='settings') {
    const tab = pluginSettingsTabId(item);
    if (tab) openSettings(tab);
    return;
  }
  window.dispatchEvent(new CustomEvent('poem-plugin-navigate',{detail:{pluginId:item.id,route:item.ui?.route}}));
}
