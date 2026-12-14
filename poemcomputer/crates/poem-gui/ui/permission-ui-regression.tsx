import React from 'react';
import { createRoot } from 'react-dom/client';
import { PermissionsSettings } from './src/components/settings/PermissionsSettings';
import { useConfigStore } from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

// 内存里的“后端”：只实现权限页用到的命令，并把每次调用记下来，供浏览器端断言。
const builtin = (id: string) => ({ id, name: '', description: '', level: id, builtin: true });
let presets: any[] = ['ask_external', 'risk_only', 'full_access'].map(builtin);
let activePreset: string | null = 'ask_external';
let globalToolRules: any[] = [];
const projectRules: Record<string, any[]> = { 'D:/proj-a': [], 'D:/proj-b': [] };
const trusted = new Set<string>(['D:/proj-b']);
const existing = new Set<string>(['D:/proj-a', 'D:/proj-b', 'D:/proj-new']);
const calls: { command: string; args: any }[] = [];
const prompts: string[] = [];

(window as any).confirm = (message: string) => { prompts.push(message); return true; };

const ok = <T,>(value: T) => structuredClone(value);

(window as any).__TAURI_INTERNALS__ = { invoke: async (command: string, args: any = {}) => {
  calls.push({ command, args: structuredClone(args) });
  switch (command) {
    case 'gui_load_locale': return chinese;
    case 'has_workspace_config': return true;
    case 'get_global_permission_preset': return activePreset;
    case 'list_permission_presets': return ok(presets);
    case 'save_permission_presets': {
      presets = structuredClone(args.presets);
      if (!presets.some(item => item.id === activePreset)) activePreset = 'ask_external';
      return ok(presets);
    }
    case 'set_permission_preset': {
      activePreset = args.preset; return;
    }
    case 'export_permission_presets': return JSON.stringify({ format: 'poem-permission-presets', version: 1, presets });
    case 'import_permission_presets': return { presets: ok(presets), summary: { added: 0, updated: 0, skipped: presets.length, elevated: 0 } };
    case 'list_global_permission_rules': return ok(globalToolRules);
    case 'save_global_permission_rules': {
      globalToolRules = structuredClone(args.rules); return;
    }
    case 'list_project_permission_rules': return [];
    case 'list_available_permission_tools':
      return ['Read', 'Write', 'Bash'].map(name => ({ name, category: '文件', default_behavior: 'ask', behavior: globalToolRules.find(rule => rule.tool_name === name)?.behavior || 'ask' }));
    case 'migrate_legacy_terminal_rules_to_current_project': return { found: 0, moved: 0, target: null };
    case 'list_terminal_rule_projects':
      return [
        ...['D:/proj-a', 'D:/proj-b'].map((path, index) => ({ path, exists: true, rule_count: projectRules[path].length, current: index === 0, trusted: trusted.has(path), trust_direct: trusted.has(path), trust_inherited_from: null })),
        { path: 'D:/gone', exists: false, rule_count: 0, current: false, trusted: false },
      ];
    case 'validate_project_path':
      if (!existing.has(args.path)) throw new Error(`项目路径不存在：${args.path}`);
      projectRules[args.path] ??= []; return args.path;
    case 'list_project_terminal_rules':
      if (!existing.has(args.project) && !(args.project in projectRules)) throw new Error('项目路径不存在');
      return ok(projectRules[args.project] ?? []);
    case 'save_project_terminal_rules': projectRules[args.project] = structuredClone(args.rules); return;
    case 'trust_project': trusted.add(args.project); return;
    case 'untrust_project': trusted.delete(args.project); return;
    default: return null;
  }
}};

(window as any).uiTest = {
  calls: () => structuredClone(calls),
  prompts: () => [...prompts],
  state: () => structuredClone({ presets, activePreset, globalToolRules, projectRules, trusted: [...trusted] }),
  reset: () => { calls.length = 0; prompts.length = 0; },
};

useConfigStore.setState({ config: { language: 'zh-CN', working_directory: 'D:/proj-a', sandbox: { enabled: false }, permission_rules: [], attachment_access_restricted: true } as any, hasWorkspaceConfig: true });
createRoot(document.getElementById('test-root')!).render(<main className="p-4" style={{ width: 900 }}><PermissionsSettings /></main>);
