import { useUIStore } from '../stores/useUIStore';

/** Subset of a tool result that plugins may inspect. Kept structural to avoid store imports. */
export interface PluginToolResult {
  tool_name?: string;
  tool_use_id?: string;
  error?: unknown;
  result?: unknown;
}

export type SettingsGroup = 'basics' | 'ai' | 'system';

export const pluginSettingsTabIds = (): string[] => installedPluginSettingsTabs().map(tab => tab.id);

/** Called for every tool result received from the backend. Must be cheap and idempotent. */
export function notifyPluginsToolResult(toolUse: PluginToolResult): void {
  notifyInstalledPluginToolResult(toolUse, pluginId => useUIStore.getState().openPluginDialog(pluginId));
}

// ---------------------------------------------------------------------------------------------
// Installed plugins (loaded from the plugin catalog at run time)
// ---------------------------------------------------------------------------------------------

export interface InstalledPluginSettingsTab {
  pluginId: string;
  id: string;
  group: SettingsGroup;
  title: string;
  keywords: string[];
}

export interface InstalledPluginDialog {
  pluginId: string;
  title: string;
  marker: string;
}

export type PluginSlotName = 'settings.api.sidebar.footer' | 'rail.products' | 'rail.footer' | 'sidebar.toolbar' | 'sidebar.footer'
  | 'input.toolbar' | 'message.actions' | 'settings.nav.footer';
export type PluginSlotAction =
  | { type: 'plugin-request' } | { type: 'open-dialog' } | { type: 'open-page' } | { type: 'open-settings'; tab: string } | { type: 'open-external'; url: string };
export interface InstalledPluginSlot {
  pluginId: string;
  pluginName: string;
  slot: PluginSlotName;
  id: string;
  type: 'button';
  label: string | Record<string, string>;
  icon?: string;
  order: number;
  action: PluginSlotAction;
  route?: string;
}

export interface InstalledPluginCommand {
  pluginId: string;
  pluginName: string;
  name: string;
  description: string | Record<string, string>;
  argumentHint?: string;
}

interface CatalogUi {
  slots?: unknown;
  commands?: unknown;
  settingsTab?: { id?: unknown; group?: unknown; title?: unknown; keywords?: unknown };
  dialog?: { title?: unknown; marker?: unknown };
}
interface CatalogItem {
  id: string;
  name: string;
  kind: string;
  enabled: boolean;
  status: string;
  ui?: CatalogUi & Record<string, unknown>;
}

let installedTabs: InstalledPluginSettingsTab[] = [];
let installedDialogs: InstalledPluginDialog[] = [];
let installedSlots: InstalledPluginSlot[] = [];
let installedNames = new Map<string, string>();
let installedCommands: InstalledPluginCommand[] = [];
const listeners = new Set<() => void>();

const isGroup = (value: unknown): value is SettingsGroup => value === 'basics' || value === 'ai' || value === 'system';

/** Replaces the run-time contributions from an up-to-date plugin catalog. */
export function setInstalledPluginContributions(items: CatalogItem[]): void {
  const tabs: InstalledPluginSettingsTab[] = [];
  const dialogs: InstalledPluginDialog[] = [];
  const slots: InstalledPluginSlot[] = [];
  const names = new Map<string, string>();
  const commands: InstalledPluginCommand[] = [];
  const seen = new Set<string>();
  for (const item of items) {
    if (item.kind === 'plugin') names.set(item.id, item.name);
    if (item.kind !== 'plugin' || !item.enabled || item.status === 'invalid') continue;
    if (Array.isArray(item.ui?.commands)) {
      for (const raw of item.ui.commands as Record<string, unknown>[]) {
        if (!raw || typeof raw.name !== 'string' || (typeof raw.description !== 'string' && typeof raw.description !== 'object')) continue;
        commands.push({ pluginId: item.id, pluginName: item.name, name: raw.name, description: raw.description as string | Record<string, string>,
          argumentHint: typeof raw.argumentHint === 'string' ? raw.argumentHint : undefined });
      }
    }
    if (Array.isArray(item.ui?.slots)) {
      for (const raw of item.ui.slots as Record<string, unknown>[]) {
        if (!raw || raw.type !== 'button' || typeof raw.slot !== 'string' || typeof raw.id !== 'string') continue;
        const label = raw.label;
        if (typeof label !== 'string' && (typeof label !== 'object' || !label || Array.isArray(label))) continue;
        if (slotLabel(label as string | Record<string, string>, 'en') === '') continue;
        slots.push({
          pluginId: item.id, pluginName: item.name, slot: raw.slot as PluginSlotName, id: raw.id, type: 'button',
          label: label as string | Record<string, string>, icon: typeof raw.icon === 'string' ? raw.icon : undefined,
          order: typeof raw.order === 'number' ? raw.order : 0,
          action: (raw.action && typeof raw.action === 'object' ? raw.action : { type: 'plugin-request' }) as PluginSlotAction,
          route: typeof item.ui?.route === 'string' ? item.ui.route : undefined,
        });
      }
    }
    const tab = item.ui?.settingsTab;
    if (tab && typeof tab.id === 'string' && isGroup(tab.group) && !seen.has(tab.id)) {
      seen.add(tab.id);
      tabs.push({
        pluginId: item.id,
        id: tab.id,
        group: tab.group,
        title: typeof tab.title === 'string' && tab.title.trim() ? tab.title : item.name,
        keywords: Array.isArray(tab.keywords) ? tab.keywords.filter((k): k is string => typeof k === 'string') : [],
      });
    }
    const dialog = item.ui?.dialog;
    if (dialog && typeof dialog === 'object') {
      // marker is optional: without it the dialog opens only from a slot button (open-dialog).
      dialogs.push({ pluginId: item.id, title: typeof dialog.title === 'string' && dialog.title ? dialog.title : item.name, marker: typeof dialog.marker === 'string' ? dialog.marker : '' });
    }
  }
  installedTabs = tabs;
  installedDialogs = dialogs;
  installedSlots = slots;
  installedNames = names;
  installedCommands = commands;
  listeners.forEach(listener => listener());
}

export const installedPluginSettingsTabs = (): InstalledPluginSettingsTab[] => installedTabs;
/** Display name for a plugin id (falls back to the id when the plugin is no longer installed). */
export const pluginDisplayName = (id: string): string => installedNames.get(id) ?? id;
export const installedPluginCommands = (): InstalledPluginCommand[] => installedCommands;
export const installedPluginSlots = (): InstalledPluginSlot[] => installedSlots;
export const installedPluginDialogs = (): InstalledPluginDialog[] => installedDialogs;
export function subscribeInstalledPlugins(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/**
 * Opens an installed plugin's dialog when one of its tool results carries the plugin's marker.
 * Matching is by plugin: a result only opens the dialog of the plugin whose tool produced it.
 */
export function notifyInstalledPluginToolResult(toolUse: PluginToolResult, open: (pluginId: string) => void): void {
  const name = toolUse.tool_name ?? '';
  if (!name) return;
  const text = [toolUse.error, typeof toolUse.result === 'string' ? toolUse.result : JSON.stringify(toolUse.result ?? '')]
    .filter(Boolean)
    .join('\n');
  for (const dialog of installedDialogs) {
    if (!isToolOfPlugin(name, dialog.pluginId)) continue;
    if (dialog.marker && text.includes(dialog.marker)) open(dialog.pluginId);
  }
}

/**
 * True only for tools served by the MCP servers of plugin `pluginId`.
 *
 * The host registers a plugin's server as `plugin:<id>:<server>` and the model sees its tools as
 * `mcp__<server with every non [A-Za-z0-9_-] character replaced by _>__<tool>`, i.e.
 * `mcp__plugin_<id>_<server>__<tool>`. Matching the exact prefix (not "contains the id") keeps a
 * third-party server that merely has a similar name from opening a plugin's dialog.
 */
export function isToolOfPlugin(toolName: string, pluginId: string): boolean {
  const safeId = pluginId.replace(/[^A-Za-z0-9_-]/g, '_');
  return toolName.startsWith(`mcp__plugin_${safeId}_`);
}

/** Picks the label for the app language: exact tag, same language, English, then any. */
export function slotLabel(label: string | Record<string, string>, locale: string): string {
  if (typeof label === 'string') return label;
  const wanted = locale.replace(/_/g, '-').toLowerCase();
  // Only plain strings are usable; anything else (nested objects, numbers) is ignored.
  const entries = Object.entries(label)
    .filter((entry): entry is [string, string] => typeof entry[1] === 'string' && entry[1].trim() !== '')
    .map(([k, v]) => [k.replace(/_/g, '-').toLowerCase(), v] as const);
  const find = (pred: (tag: string) => boolean) => entries.find(([tag]) => pred(tag))?.[1];
  return find(tag => tag === wanted) ?? find(tag => tag.split('-')[0] === wanted.split('-')[0])
    ?? find(tag => tag.split('-')[0] === 'en') ?? entries[0]?.[1] ?? '';
}

