import type { SettingsTab } from '../../stores/useUIStore';
import { numericAppearanceFields } from '../../utils/appearance';

export interface SettingsSearchEntry {
  tab: SettingsTab;
  settingId?: string;
  key?: string;
  text?: string;
  keywords?: string;
}

// Index only setting labels, never user values, API keys or fetched account data.
const translated = (tab: SettingsTab, keys: string[]): SettingsSearchEntry[] => keys.map(key => ({ tab, key }));
const literal = (tab: SettingsTab, texts: string[]): SettingsSearchEntry[] => texts.map(text => ({ tab, key: text }));
export function getSettingsSearchEntries(): SettingsSearchEntry[] { return [
  { tab: 'appearance', key: 'settings.page.background', keywords: '设置 背景 图片 贴图 透明度 settings background image opacity' },
  ...translated('general', ['settings.workingDirectory']),
  ...literal('general', ['ui.text.4756b0236276', 'ui.text.423f51a28678', 'ui.text.faf1ee3055a6', 'ui.text.cdeb65de86db', 'ui.text.bea08e218a7a', 'ui.text.7e90d4702fd7', 'ui.text.b74bd6140484', 'ui.text.c8eb0917ba6d', 'ui.text.f9a5805ff7d2']),
  { tab: 'general', key: 'ui.text.096dd5ee1fad', keywords: '默认目录 会话工作目录 work workspace session uid poemai default directory folder' },
  { tab: 'general', key: 'ui.text.423f51a28678', keywords: 'WSL 发行版 Linux Shell native 本机 Python Node.js 运行时' },
  ...literal('appearance', ['ui.text.106de8b95d02', 'ui.text.6152ccebeabc', 'ui.text.f84e05423960', 'ui.text.f8089f720c74', 'ui.text.09d5cf867e95', 'ui.text.384079ba661e', 'ui.text.c5dd18671a60', 'ui.text.078838da4218', 'ui.text.52a039f438fd', 'ui.text.3b8ff71f1feb', 'ui.text.75ec953ae9c0', 'ui.text.59e9bfab2c89', 'ui.text.11e3b97648a6', 'ui.text.9c099ec034ea', 'ui.text.02d9949e845a', 'ui.text.bc0e09bf219c']),
  ...numericAppearanceFields.map(([key, label]) => ({ tab: 'appearance' as const, text: label, settingId: `appearance-${key}` })),
  ...['appearance.surface.transparent', 'appearance.surface.backgroundOpacity'].map((key, index) => ({tab: 'appearance' as const, key, settingId: index ? 'surface-background-opacity' : 'surface-transparent', keywords: '透明 背景 输入框 遮挡 opacity transparency composer background'})),
  {tab: 'appearance', key: 'ui.text.36887d9b2ad3', keywords: '图片 壁纸 图标栏 聊天记录 整栏 background wallpaper image rail sidebar composer'},
  ...literal('memory', ['ui.text.a42f1fdb3725', 'ui.text.063518112dcb', 'ui.text.8c77e48246ca', 'ui.text.16cdd507984b', 'ui.text.131cc2795468', 'ui.text.ddd5af2bd10a', 'ui.text.bbdeceff0db0', 'ui.text.1c0a2de8767f', 'ui.text.b874ce33e106', 'ui.text.864960c29970', 'ui.text.013fef90c6d4', 'ui.text.53c739901e6a', 'ui.text.99bf3d6c9375', 'ui.text.b2ce1cfbd77f', 'ui.text.d7e6a3743c42']),
  { tab: 'memory', key: 'ui.text.013fef90c6d4', keywords: '本地 SQLite CPU 向量 数据库 vector database 内部 存储' },
  { tab: 'memory', key: 'ui.text.53c739901e6a', keywords: '本地 内存 缓存 激活 间隔 容量 预热 local activation' },
  ...translated('language', ['settings.language']),
  ...translated('api', ['plugins.marketplace.settingsTitle', 'plugins.marketplace.url', 'plugins.marketplace.publicKey']),
  { tab: 'api', key: 'ui.text.9976867c044d', keywords: 'API key base URL 模型 密钥 地址 供应商 provider OpenAI Anthropic DeepSeek 文本 图像 视频 视觉 语音 超时 重试 代理 temperature tokens' },
  ...translated('plugins', ['plugins.settings.installed', 'plugins.settings.mcpAdvanced']),
  { tab: 'plugins', key: 'plugins.settings.installed', keywords: 'MCP skill 技能 插件 连接 扩展 安装 plugin connection' },
  ...translated('permissions', ['permission.strategyTitle', 'permission.presetsTitle', 'permission.responseTimeout', 'permission.terminalRules', 'permission.toolPermissions']),
  ...translated('security', ['security.title', 'security.fileAccess', 'security.sandboxTitle', 'security.basicIsolationTitle', 'security.enableSandbox', 'security.failIfUnavailable', 'security.allowUnsandboxed', 'security.networkAccessTitle', 'security.allowedDomains', 'security.allowedUnixSockets', 'security.httpProxyPort', 'security.socksProxyPort', 'security.filesystemTitle', 'security.allowWrite', 'security.denyWrite', 'security.allowRead', 'security.denyRead', 'security.commandExceptionsTitle', 'security.excludedCommands', 'security.advancedJson']),
  ...translated('usage', ['usage.title', 'usage.totalRequests', 'usage.totalTokens', 'usage.totalCost', 'usage.todayRequests', 'usage.chatHistory', 'usage.heatmapTitle']),
  ...translated('agents', ['agents.title', 'agents.activeTitle', 'agents.planList', 'agents.runtimeDefinitions']),
  ...translated('prompts', ['prompts.title', 'prompts.newTemplate']),
  ...translated('cache', ['cache.title', 'cache.poemProjectDirectory', 'cache.poemaiWorkspaceCache', 'cache.poemDiagnostics', 'cache.poemaiSessions', 'cache.importOpen']),
]; }

export function normalizeSettingsSearch(value: string): string {
  return value.normalize('NFKC').toLocaleLowerCase().replace(/\s+/g, ' ').trim();
}

export function findSettingTarget(root: HTMLElement, title: string, settingId?: string): HTMLElement | undefined {
  if (settingId) {
    const control = Array.from(root.querySelectorAll<HTMLElement>('[id]')).find(node => node.id === settingId);
    if (control) return control.closest<HTMLElement>('.appearance-row') ?? control;
  }
  const needle = normalizeSettingsSearch(title);
  if (!needle) return;
  // Prefer a label or heading over a whole panel containing the same text.
  const candidates = Array.from(root.querySelectorAll<HTMLElement>('h2,h3,h4,h5,label,summary,p,span,strong,[aria-label]'));
  const text = (element: HTMLElement) => normalizeSettingsSearch(element.getAttribute('aria-label') || element.textContent || '');
  return candidates.find(element => text(element) === needle)
    ?? candidates.filter(element => text(element).startsWith(needle)).sort((a, b) => text(a).length - text(b).length)[0];
}

export interface SettingsSearchResult {
  tab: SettingsTab;
  settingId?: string;
  title: string;
  keywords: string;
}

export function searchSettings(entries: SettingsSearchResult[], query: string, tabTitle: (tab: SettingsTab) => string): SettingsSearchResult[] {
  const normalized = normalizeSettingsSearch(query);
  if (!normalized) return [];
  const terms = normalized.split(' ');
  const matches = new Map<string, SettingsSearchResult>();
  for (const entry of entries) {
    const text = normalizeSettingsSearch(`${tabTitle(entry.tab)} ${entry.title} ${entry.keywords}`);
    if (terms.every(term => text.includes(term))) matches.set(`${entry.tab}:${entry.title}`, entry);
  }
  return [...matches.values()].sort((a, b) => Number(normalizeSettingsSearch(b.title) === normalized) - Number(normalizeSettingsSearch(a.title) === normalized));
}
