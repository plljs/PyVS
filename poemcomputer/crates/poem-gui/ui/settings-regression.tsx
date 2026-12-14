import React from 'react';
import { createRoot } from 'react-dom/client';
import { PermissionsSettings } from './src/components/settings/PermissionsSettings';
import { SecuritySettings } from './src/components/settings/SecuritySettings';
import { useConfigStore } from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';
let saved: any = { language: 'zh-CN', working_directory: 'D:/isolated-test', sandbox: { enabled: false }, permission_rules: [{ id: 'offline-deny', tool_name: 'mcp__offline__modify', behavior: 'deny', hard_deny: true }, { id: 'wildcard-deny', tool_name: 'mcp__restricted__*', behavior: 'deny', hard_deny: true }], attachment_access_restricted: true, auto_persist_always_allow_terminal_commands: true };
const calls: any[] = [];
(window as any).__TAURI_INTERNALS__ = { invoke: async (command: string, args: any) => {
  if (command === 'gui_load_locale') return chinese;
  if (command === 'has_workspace_config') return true;
  if (command === 'get_base_config') return structuredClone(saved);
  if (command === 'get_runtime_projection') return { skills: [], agents: [], permission_rules: saved.permission_rules };
  if (command === 'get_sandbox_settings') return { value: structuredClone(saved.sandbox) };
  if (command === 'get_permission_preset' || command === 'get_global_permission_preset') return saved.sandbox.permissionPreset || null;
  if (command === 'list_permission_presets') return ['ask_external','risk_only','full_access'].map(id => ({ id, name: '', description: '', level: id, builtin: true }));
  if (command === 'set_permission_preset') { calls.push({command,args:structuredClone(args)}); saved.sandbox.permissionPreset = args.preset; saved.attachment_access_restricted = args.preset !== 'full_access'; return; }
  if (command === 'list_global_permission_rules') return structuredClone(saved.permission_rules);
  if (command === 'list_terminal_rule_projects') return [{ path: 'D:/isolated-test', exists: true, rule_count: 0, current: true, trusted: true }];
  if (command === 'migrate_legacy_terminal_rules_to_current_project') return { found: 0, moved: 0, target: null };
  if (command === 'list_project_terminal_rules') return [];
  if (command === 'list_project_permission_rules') return [];
  if (command === 'validate_project_path') return args.path;
  if (command === 'trust_project') return;
  if (command === 'list_available_permission_tools') return ['Read', 'Write', 'Bash'].map(name => ({name, category: 'tools', default_behavior: 'ask', behavior: saved.permission_rules.find((rule: any) => rule.tool_name === name)?.behavior || 'ask'}));
  if (command.startsWith('save_')) {
    calls.push({command, args: structuredClone(args)});
    await new Promise(resolve => setTimeout(resolve, 80));
    if (command === 'save_global_permission_rules') saved.permission_rules = args.kind === 'command' ? [...saved.permission_rules.filter((rule: any) => !rule.command_pattern), ...args.rules] : [...saved.permission_rules.filter((rule: any) => rule.command_pattern), ...args.rules];
    else saved = { ...saved, ...args.config };
    return;
  }
  return false;
}};
useConfigStore.setState({ config: saved, hasWorkspaceConfig: true });
(window as any).settingsTest = { calls, saved: () => structuredClone(saved), concurrent: () => Promise.all([
  useConfigStore.getState().saveConfigPatch({ auto_persist_always_allow_terminal_commands: false }),
  useConfigStore.getState().saveConfigPatch({ permission_response_timeout_secs: 42 }),
]) };
function Harness() {
  const [page, setPage] = React.useState('permissions');
  return <main className="p-4"><nav><button onClick={() => setPage('permissions')}>权限页</button><button onClick={() => setPage('security')}>安全页</button></nav>{page === 'permissions' ? <PermissionsSettings /> : <SecuritySettings />}</main>;
}
createRoot(document.getElementById('test-root')!).render(<Harness />);
