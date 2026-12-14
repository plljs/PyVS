import {pluginSettingsTabIds} from '../plugins/registry';
export interface ResourceSelection { sessionId:string; id:string; target:string; kind:'file'|'web'|'plugin'; title:string; pluginPanelId?:string; pluginOpenToken?:number; pluginPageId?:string; revision?:string; ownerPluginId?:string; preview?:import('./pluginWorkspace').PluginDocumentPreview }
export function resourceTarget(href:string|undefined,label:string): {kind:'file'|'web';target:string}|null {
  let target=(href || '').trim();
  if (!target && /(?:\.[a-z0-9]{1,12}|Dockerfile|Makefile)$/i.test(label.trim())) target=label.trim();
  if (!target || target.startsWith('#')) return null;
  if (/^https?:\/\//i.test(target)) {try {const url=new URL(target);return {kind:'web',target:url.href};}catch{return null;}}
  if (/^[a-z][a-z0-9+.-]*:/i.test(target) && !/^[a-z]:[\\/]/i.test(target) && !/^file:/i.test(target)) return null;
  return {kind:'file',target};
}
export const SETTINGS_TABS = ['memory','appearance','general','api','language','plugins','permissions','security','usage','agents','prompts','cache'] as const;
/** Matches `poemai://settings/<tab>` for built-in tabs and tabs contributed by UI plugins. */
export function settingsLinkRegExp():RegExp{return new RegExp('^poemai://settings/(' + [...SETTINGS_TABS,...pluginSettingsTabIds()].join('|') + ')$');}
export const MCP_CONSENT_LINK = /^poemai:\/\/mcp\/(grant|revoke)\/([^/?#\s]+)$/i;
export function resourceUrlTransform(value:string):string { return /^poemai:\/\/sessions\/[a-z0-9_-]+(?:\?|$)/i.test(value) || MCP_CONSENT_LINK.test(value) || settingsLinkRegExp().test(value) || /^data:(image\/(png|jpeg|gif|webp)|audio\/(wav|mpeg|mp3|mp4|ogg|webm|flac));base64,[A-Za-z0-9+/=]+$/.test(value) || resourceTarget(value,'') ? value : ''; }
