import { invoke } from '@tauri-apps/api/core';
export type PluginKind = 'skill' | 'mcp' | 'plugin' | 'page' | 'workflow' | 'command';
export type ExtensionOrigin = 'builtin' | 'bundled' | 'third_party';
export interface InstalledExtension {
  preflight?: { ready: boolean; checks: { code: string; status: 'pass' | 'error' | 'warning'; message: string; remediation?: string | null }[] } | null;
  hostPermissions?: { declaredScopes: number; blanketGrants: number; customRules: number } | null;
  /** Static package checks only; runtime connection and permission grants are separate. */
  readiness: 'checks_pass' | 'checks_blocked' | 'invalid' | 'unknown' | 'running' | string;
  id: string; name: string; description: string; kind: PluginKind; origin: ExtensionOrigin;
  iconUrl?: string | null; iconCustomized?: boolean;
  version?: string; enabled: boolean; toggleSupported: boolean; manageSupported?: boolean; runtimeId: string;
  source?: string; detail?: string; tags: string[]; categories: PluginKind[];
  status: string; children: InstalledExtension[]; capabilities: string[]; ui?: { route?: string; title?: string; icon?: string; navigation?: string; [key: string]: unknown }; 
}
export interface PluginCatalog { items: InstalledExtension[]; diagnostics: string[] }
export function normalizePluginUi(item:InstalledExtension):InstalledExtension {
 const children=item.children.map(normalizePluginUi);
 const embedded=typeof (item.ui?.embed as {exe?:unknown}|undefined)?.exe==='string';
 if(!item.ui||(!embedded&&(typeof item.ui.entry!=='string'||!item.ui.entry.trim())))return {...item,children};
 return {...item,children,ui:{...item.ui,route:item.ui.route?.trim()||`plugin:${item.id}`,title:item.ui.title||item.name,navigation:item.ui.navigation||'product-rail'}};
}
export const loadPluginCatalog = async () => {const catalog=await invoke<PluginCatalog>('list_plugin_catalog');return {...catalog,items:catalog.items.map(normalizePluginUi)};};
export async function toggleExtension(item: InstalledExtension) {
  if (!item.toggleSupported) throw new Error('This component is managed by its package or runtime');
  try {
    await invoke('set_plugin_enabled', { kind: item.kind, id: item.id, enabled: !item.enabled });
  } finally {
    // A host error can follow a committed state change or failed cleanup.
    window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
  }
}
export async function applyPluginPlan(inputPath: string): Promise<string> {
  const path = inputPath.trim();
  if (!path) throw new Error('A plugin apply plan path is required');
  const result = await invoke<string>('apply_plugin_plan', { input: path });
  window.dispatchEvent(new Event('poem-plugin-catalog-changed'));
  return result;
}
export type PluginStatusFilter = 'all' | 'enabled' | 'disabled' | 'attention';
export function hasExtensionIssues(item: InstalledExtension): boolean {
  return ['invalid', 'incompatible', 'failed', 'error', 'policy_blocked', 'auth_required', 'authentication_error', 'authentication_unsupported', 'connection_error', 'source_blocked', 'supervisor_unavailable', 'config_error'].includes(item.status)
    || ['invalid', 'blocked', 'checks_blocked'].includes(item.readiness)
    || item.children.some(hasExtensionIssues);
}
export function filterExtensions(items: InstalledExtension[], query: string, kind: 'all' | PluginKind, origin: 'all' | ExtensionOrigin, status: PluginStatusFilter) {
  const terms = query.toLocaleLowerCase().trim().split(/\s+/).filter(Boolean);
  return items.filter(item => (kind === 'all' || item.categories.includes(kind))
    && (origin === 'all' || item.origin === origin)
    && (status === 'all' || status === 'enabled' && item.enabled || status === 'disabled' && !item.enabled || status === 'attention' && hasExtensionIssues(item))
    && terms.every(term => [item.name, item.id, item.description, item.source, item.detail, ...item.tags,
      ...item.children.flatMap(child => [child.name, child.description, child.source])].filter(Boolean).join(' ').toLocaleLowerCase().includes(term)));
}
