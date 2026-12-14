import { invoke } from '@tauri-apps/api/core';
import { translate } from '../i18n';
import { useConfigStore } from '../stores/useConfigStore';
import { useMessageStore } from '../stores/useMessageStore';
import { useSessionStore } from '../stores/useSessionStore';
import { installedPluginCommands, pluginSettingsTabIds, slotLabel } from '../plugins/registry';
import { useUIStore, type SettingsTab } from '../stores/useUIStore';

export interface PluginCommandBinding { name: string; revision: string; workspace: string; sessionId?: string | null; sessionGeneration?: string | null }

export interface SlashCommand {
  id: string;
  title: string;
  description: string;
  category: string;
  aliases?: string[];
  local?: boolean;
  plugin?: boolean;
  binding?: PluginCommandBinding | null;
  /** Runs in the plugin process (ui.commands) instead of being expanded into a model prompt. */
  process?: { pluginId: string; name: string };
}

const command = (
  id: string,
  title: string,
  description: string,
  category: string,
  options: Pick<SlashCommand, 'aliases' | 'local'> = {},
): SlashCommand => ({ id, title, description, category, ...options });

// 保持此目录与用户可执行的 TUI 命令面板对齐。从外部构建中移除或
// 限制为内部用户的命令不得被公开。
export const TUI_SLASH_COMMANDS: readonly SlashCommand[] = [
  command('help', 'Help', 'Show help and keybindings', 'Core', { local: true }),
  command('settings', 'Settings', 'Open settings', 'Core', { local: true }),
  command('config', 'Edit Config', 'Edit configuration', 'Core', { local: true }),
  command('clear', 'Clear Conversation', 'Clear the current conversation', 'Core', { aliases: ['reset', 'new'], local: true }),
  command('resume', 'Resume Session', 'Browse previous sessions', 'Core', { local: true }),
  command('keybindings', 'Keybindings', 'View keyboard shortcuts', 'Core', { local: true }),
  command('model', 'Switch Model', 'Change the active model', 'Model', { local: true }),
  command('theme', 'Switch Theme', 'Change the color theme', 'Model', { local: true }),
  command('color', 'Color Settings', 'Configure the color scheme', 'Model', { local: true }),
  command('effort', 'Effort Level', 'Set reasoning effort', 'Model'),
  command('fast', 'Fast Mode', 'Toggle fast response mode', 'Model'),
  command('goal', 'Goal', 'Start, pause, resume and verify a persistent goal', 'Conversation'),
  command('compose', 'Compose', 'Execute a goal with selected skills and agents', 'Conversation'),
  command('import', 'Import Session', 'Import a portable session bundle', 'Conversation'),
  command('compact', 'Compact Conversation', 'Summarize and compact context', 'Conversation'),
  command('export', 'Export Conversation', 'Export the current conversation', 'Conversation', { local: true }),
  command('copy', 'Copy Last Response', 'Copy the last assistant response', 'Conversation', { local: true }),
  command('rename', 'Rename Session', 'Rename the current session', 'Conversation'),
  command('rewind', 'Rewind Conversation', 'Rewind to a previous point', 'Conversation', { local: true }),
  command('plan', 'Plan Mode', 'Enter plan mode', 'Conversation'),
  command('doctor', 'Run Diagnostics', 'Check system health', 'Tools'),
  command('diff', 'View Diff', 'View code changes', 'Tools'),
  command('review', 'Code Review', 'Review code changes', 'Tools'),
  command('branch', 'Branch Management', 'Manage Git branches', 'Tools'),
  command('pr-comments', 'PR Comments', 'View pull request comments', 'Tools'),
  command('add-dir', 'Add Directory', 'Add a workspace directory', 'Tools'),
  command('context', 'Context Info', 'Show context information', 'Tools'),
  command('memory', 'Memory', 'View and manage memory', 'Tools'),
  command('mcp', 'MCP Servers', 'Manage MCP connections (grant | revoke | approve <server>)', 'MCP', { local: true }),
  command('chrome', 'Chrome Integration', 'Manage Chrome integration', 'MCP'),
  command('hooks', 'Hooks', 'Manage event hooks', 'MCP'),
  command('skills', 'Skills', 'View available skills', 'MCP', { local: true }),
  command('plugin', 'Plugins', 'Manage plugins', 'MCP'),
  command('reload-plugins', 'Reload Plugins', 'Reload all plugins', 'MCP'),
  command('permissions', 'Permission Settings', 'Manage permission rules', 'Security', { local: true }),
  command('sandbox', 'Sandbox Settings', 'Configure sandbox isolation', 'Security', { local: true }),
  command('privacy-settings', 'Privacy Settings', 'Configure privacy options', 'Security', { local: true }),
  command('stats', 'Statistics', 'Show usage statistics', 'Stats', { local: true }),
  command('status', 'Status', 'Show runtime status', 'Stats', { local: true }),
  command('cost', 'Cost Tracking', 'Show cost breakdown', 'Stats', { local: true }),
  command('usage', 'Token Usage', 'Show token usage details', 'Stats', { local: true }),
  command('extra-usage', 'Extra Usage', 'Show extra usage details', 'Stats', { local: true }),
  command('agents', 'Agents', 'Manage AI agents', 'Agents', { local: true }),
  command('agents-platform', 'Agents Platform', 'Open the agents platform', 'Agents', { local: true }),
  command('tasks', 'Task List', 'View background tasks', 'Agents', { local: true }),
  command('teleport', 'Teleport', 'Move to another session', 'Agents', { local: true }),
  command('desktop', 'Desktop Mode', 'Use desktop layout', 'UI', { local: true }),
  command('session', 'Session Management', 'Browse and manage sessions', 'Session', { local: true }),
];

// Presentation definitions must survive a command being hidden and later restored.
const builtinPresentation = new Map(TUI_SLASH_COMMANDS.map(item => [item.id, item]));
/** Each composer owns one catalog; another panel cannot publish into it. */
export class SlashCommandCatalog {
  private request = 0;
  private mountId = 0;
  private active = true;
  private entries: SlashCommand[] = [];
  private owner: { sessionId?: string; workspace?: string } | null = null;

  mount(): () => void {
    const id = ++this.mountId;
    this.active = true;
    let config = useConfigStore.getState().config;
    const unsubscribe = useConfigStore.subscribe(state => {
      if (state.config !== config) { config = state.config; this.invalidate(); }
    });
    return () => {
      unsubscribe();
      if (id === this.mountId) { this.active = false; this.invalidate(); }
    };
  }

  invalidate(): void { ++this.request; this.owner = null; }

  commands(sessionId?: string): readonly SlashCommand[] {
    if (this.active && this.owner?.sessionId === sessionId && this.owner
        && this.owner.workspace === useConfigStore.getState().config?.working_directory) return this.entries;
    // Native goal controls revalidate on dispatch and must remain usable while refreshing.
    return ['settings', 'goal', 'compose'].flatMap(name => {
      const item = builtinPresentation.get(name);
      return item ? [item] : [];
    });
  }

  async refresh(sessionId?: string, isCurrent = () => true): Promise<boolean> {
    const request = ++this.request;
    this.owner = null;
    const workspace = useConfigStore.getState().config?.working_directory;
    let stale = false;
    const unsubscribe = useConfigStore.subscribe(state => {
      if (state.config?.working_directory !== workspace) stale = true;
    });
    try {
      const entries = await invoke<{ name: string; description: string; aliases: string[]; plugin?: boolean; binding?: PluginCommandBinding | null }[]>(
        'list_gui_slash_commands', { sessionId: sessionId || null });
      if (!this.active || request !== this.request || stale || !isCurrent()
          || useConfigStore.getState().config?.working_directory !== workspace) return false;
      const items = entries.map(item => ({ ...(item.plugin ? {} : builtinPresentation.get(item.name)),
        id: item.name, title: item.plugin ? item.name : builtinPresentation.get(item.name)?.title || item.name,
        description: item.description, category: item.plugin
          ? translate(useConfigStore.getState().config?.language, 'input.pluginCommands')
          : builtinPresentation.get(item.name)?.category || 'Core',
        aliases: item.aliases, plugin: item.plugin, binding: item.binding }));
      const settings = builtinPresentation.get('settings');
      const pluginCategory = translate(useConfigStore.getState().config?.language, 'input.pluginCommands');
      const processItems = installedPluginCommands().map(item => ({
        id: `${item.pluginId}:${item.name}`, title: `${item.pluginId}:${item.name}`,
        description: slotLabel(item.description, useConfigStore.getState().config?.language || 'en'),
        category: pluginCategory, aliases: [], plugin: false, binding: null, process: { pluginId: item.pluginId, name: item.name } } as SlashCommand));
      this.entries = [...items, ...processItems, ...(settings && !items.some(item => item.id === 'settings') ? [settings] : [])];
      this.owner = { sessionId, workspace };
      return true;
    } finally { unsubscribe(); }
  }
}

export function matchSlashCommands(input: string, commands: readonly SlashCommand[] = TUI_SLASH_COMMANDS): SlashCommand[] {
  const query = input.trim().replace(/^\//, '').toLocaleLowerCase();
  if (input.trim() && !input.trim().startsWith('/')) return [];
  return commands.filter((item) => {
    const candidates = [item.id, item.title, item.description, ...(item.aliases || [])];
    return !query || candidates.some((candidate) => fuzzyMatch(query, candidate.toLocaleLowerCase()));
  });
}

export function resolveSlashCommand(input: string, commands: readonly SlashCommand[] = TUI_SLASH_COMMANDS): { command: SlashCommand; args: string } | null {
  const match = input.trim().match(/^\/([^\s]+)(?:\s+(.*))?$/s);
  if (!match) return null;
  const name = match[1].toLocaleLowerCase();
  const found = commands.find((item) => item.id === name || item.aliases?.includes(name));
  return found ? { command: found, args: (match[2] || '').trim() } : null;
}

export async function executeLocalSlashCommand(command: SlashCommand, args: string): Promise<boolean> {
  if (command.plugin) return false;
  if (command.id === 'mcp' && args.trim()) {
    // `/mcp grant|revoke <name>`：GUI 里不直接改授权，而是打开设置并弹出确认框，
    // 由用户在界面上亲自确认（与 TUI 的交互式确认等价）。
    const match = args.trim().match(/^(grant|revoke|approve)(?:\s+(\S+))?$/i);
    // 其他 /mcp 子命令（list、enable 等）仍交给后端按 TUI 同样的方式执行。
    if (!match) return false;
    if (!match[2]) {
      useUIStore.getState().addToast({ type: 'warning', message: translate(useConfigStore.getState().config?.language, 'mcp.consent.slashUsage') });
      return true;
    }
    useUIStore.getState().requestMcpConsent(match[2], match[1].toLowerCase() as 'grant' | 'revoke' | 'approve');
    return true;
  }
  if (args.trim() && !['clear', 'settings'].includes(command.id)) return false;
  if (['tasks', 'status', 'stats', 'cost', 'usage', 'extra-usage', 'desktop'].includes(command.id)) return false;
  const ui = useUIStore.getState();
  const openSettings = (tab: SettingsTab) => {
    ui.openSettings(tab);
    return true;
  };
  switch (command.id) {
    case 'help':
    case 'keybindings':
      ui.openShortcutHelp();
      return true;
    case 'settings': {
      const tab = args.trim() || 'general';
      const tabs: SettingsTab[] = ['memory', 'appearance', 'general', 'api', 'language', 'plugins', 'permissions', 'security', 'usage', 'agents', 'prompts', 'cache', ...pluginSettingsTabIds()];
      if (!tabs.includes(tab as SettingsTab)) {
        ui.addToast({ type: 'error', message: `Unknown settings tab: ${tab}` });
        return true;
      }
      return openSettings(tab as SettingsTab);
    }
    case 'config': return openSettings('general');
    case 'model': return openSettings('api');
    case 'theme':
    case 'color': return openSettings('general');
    case 'mcp': return openSettings('plugins');
    case 'skills': return openSettings('plugins');
    case 'permissions': return openSettings('permissions');
    case 'sandbox':
    case 'privacy-settings': return openSettings('security');
    case 'agents':
    case 'agents-platform':
    case 'tasks': return openSettings('agents');
    case 'stats':
    case 'cost':
    case 'usage':
    case 'extra-usage': return openSettings('usage');
    case 'status': {
      const config = useConfigStore.getState().config;
      const session = useSessionStore.getState().currentSession;
      ui.addToast({
        type: 'info',
        message: `${config?.provider || translate(config?.language, 'settings.provider')} / ${config?.model || translate(config?.language, 'settings.model')} · ${session?.title || translate(config?.language, 'status.session')}`,
        duration: 5000,
      });
      return true;
    }
    case 'clear':
      if (args && !['confirm', '--force'].includes(args)) {
        ui.addToast({ type: 'warning', message: translate(useConfigStore.getState().config?.language, 'gui.clearUsage') });
        return true;
      }
      await useMessageStore.getState().clearMessages();
        ui.addToast({ type: 'success', message: translate(useConfigStore.getState().config?.language, 'gui.conversationCleared') });
      return true;
    case 'export':
      ui.openExportDialog();
      return true;
    case 'copy': {
      const response = [...useMessageStore.getState().messages]
        .reverse()
        .find((message) => message.role === 'assistant' && message.content.trim());
      if (!response) {
        ui.addToast({ type: 'warning', message: translate(useConfigStore.getState().config?.language, 'gui.noAssistantReply') });
        return true;
      }
      await navigator.clipboard.writeText(response.content);
        ui.addToast({ type: 'success', message: translate(useConfigStore.getState().config?.language, 'gui.replyCopied') });
      return true;
    }
    case 'resume': {
      ui.setSidebarCollapsed(false);
      ui.addToast({ type: 'info', message: translate(useConfigStore.getState().config?.language, 'gui.selectSession') });
      return true;
    }
    case 'session':
    case 'teleport':
      ui.setSidebarCollapsed(false);
      ui.addToast({ type: 'info', message: translate(useConfigStore.getState().config?.language, 'gui.selectSession') });
      return true;
    case 'reward':
    case 'rewind':
      ui.openRewindDialog();
      return true;
    case 'desktop':
      ui.addToast({ type: 'info', message: translate(useConfigStore.getState().config?.language, 'gui.desktopMode') });
      return true;
    default:
      return false;
  }
}

function fuzzyMatch(query: string, text: string): boolean {
  if (text.includes(query)) return true;
  let index = 0;
  for (const character of text) {
    if (character === query[index]) index += 1;
    if (index === query.length) return true;
  }
  return query.length === 0;
}
