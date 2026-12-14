import { translateCurrent } from "../i18n";
import { applyAppearance, type AppearanceSettings } from '../utils/appearance';
import { applyTheme } from '../utils/theme';
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { showError, showWarning, showSuccess } from '../utils/toast';
import { formatInvokeError } from '../utils/errors';

export interface Skill {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  source?: string;
  source_file?: string;
}

export interface PermissionRule {
  inherited?: boolean;
  sources?: string[];
  id: string;
  tool_name: string;
  behavior: string;
  command_pattern?: string;
  terminal?: string;
  hard_deny?: boolean;
}

export interface AgentConfig {
  id: string;
  name: string;
  model: string;
  system_prompt: string;
  enabled: boolean;
}

export type MemosLocalServicesSettings = Record<'erlang' | 'java' | 'neo4j' | 'postgres' | 'qdrant' | 'rabbitmq' | 'redis', boolean>;

export interface RuntimePreferences {
  powershellPath?: string;
  bashPath?: string;
  gitDirectory?: string;
  temporaryDirectory?: string;
  shellCacheDirectory?: string;
  cacheDirectory?: string;
  environment?: string;
  wslDistribution?: string;
  wslShell?: string;
  pythonPath?: string;
  nodePath?: string;
  memos_llm_roles?: Record<string, string>;
}

export interface AppConfig {
  api_key: string;
  base_url: string;
  provider: string;
  model: string;
  theme: string;
  custom_reasoning_effort?: string | null;
  runtime_preferences?: RuntimePreferences;
  default_shell?: string | null;
  memory_mode?: 'native' | 'memos';
  native_memory_enabled?: boolean;
  native_memory_directory?: string | null;
  memory_local_services?: MemosLocalServicesSettings;
  memory_preference_dedup?: boolean;
  memory_source_preferences?: boolean;
  memory_cross_session?: boolean;
  memory_scheduler?: { enabled: boolean; top_k: number; capacity: number; retention: number; retrieval_interval: number; activation_interval?: number; activation_capacity?: number; activation?: Record<string, unknown> | null; graph_resolution?: boolean; graph_optimization?: boolean; graph_optimization_interval?: number } | null;
  memory_vector?: {backend?:"qdrant"|"milvus";distance?:string;endpoint:string;collection:string;dimensions:number;apiKey?:string;username?:string;password?:string} | null;
  memory_reader?: Record<string, unknown> | null;
  memory_embedding?: {provider?:"openai"|"azure"|"ollama"|"ark";chunkSize?:number;multiModal?:boolean;model:string;dimensions?:number;baseUrl?:string;apiKey?:string;headers?:Record<string,string>} | null;
  appearance?: Partial<AppearanceSettings>;
  max_tokens: number;
  working_directory: string;
  default_work_directory: string;
  agent_display_names?: Record<string, string>;
  plugin_marketplace_url?: string;
  plugin_marketplace_public_key?: string;
  attachment_access_restricted: boolean;
  auto_persist_always_allow_terminal_commands: boolean;
  /** Seconds to wait for a permission answer; null/undefined means wait without a limit. */
  permission_response_timeout_secs?: number | null;
  skills: Skill[];
  permission_rules: PermissionRule[];
  sandbox: Record<string, unknown>;
  agents: AgentConfig[];
  runtime_diagnostics?: string[];
  runtime_capabilities?: RuntimeConfigProjection['capabilities'];
  language: string;
  // Phase P2-8: 高级 API 参数
  temperature?: number;
  top_p?: number;
  timeout_ms?: number;
  retry_count?: number;
  retry_interval_ms?: number;
  proxy_url?: string;
  input_price_per_million?: number;
  output_price_per_million?: number;
}

export type BaseAppConfig = Omit<AppConfig,
  | 'skills'
  | 'agents'
>;

export interface RuntimeConfigProjection {
  skills: Skill[];
  permission_rules: PermissionRule[];
  agents: AgentConfig[];
  capabilities?: {
    toolNames: string[];
    skillNames: string[];
    mcpServersConfigured: string[];
    mcpServersConnected: string[];
    mcpServersFailed: string[];
    mcpServerDiagnostics: Array<{
      name: string;
      transport: string;
      state: string;
      toolCount: number;
      resourceCount: number;
      promptCount: number;
      error?: string | null;
    }>;
    mcpServersWithTools: string[];
    agentTypes: string[];
    todoWriteAvailable: boolean;
    taskUpdateAvailable: boolean;
    sandboxEnabled: boolean;
    sandboxConfigured: boolean;
    sandboxBackendAvailable: boolean;
    sandboxSelectedBackend?: string | null;
    sandboxFailIfUnavailable: boolean;
    sandboxAllowUnsandboxedCommands: boolean;
    sandboxDegraded: boolean;
    sandboxBackends: Array<{ name: string; available: boolean }>;
    capabilityPolicyActive: boolean;
    isSubAgent: boolean;
  };
  diagnostics?: string[];
}

export type SaveAppConfig = Pick<AppConfig,
  | 'native_memory_enabled'
  | 'native_memory_directory'
  | 'memory_mode'
  | 'memory_local_services'
  | 'memory_preference_dedup'
  | 'memory_source_preferences'
  | 'memory_cross_session'
  | 'memory_scheduler'
  | 'memory_reader'
  | 'memory_embedding'
  | 'memory_vector'
  | 'api_key'
  | 'base_url'
  | 'provider'
  | 'model'
  | 'theme'
  | 'custom_reasoning_effort'
  | 'runtime_preferences'
  | 'default_shell'
  | 'appearance'
  | 'max_tokens'
  | 'working_directory'
  | 'default_work_directory'
  | 'agent_display_names'
  | 'plugin_marketplace_url'
  | 'plugin_marketplace_public_key'
  | 'attachment_access_restricted'
  | 'auto_persist_always_allow_terminal_commands'
  | 'permission_response_timeout_secs'
  | 'sandbox'
  | 'language'
  | 'temperature'
  | 'top_p'
  | 'timeout_ms'
  | 'retry_count'
  | 'retry_interval_ms'
  | 'proxy_url'
  | 'input_price_per_million'
  | 'output_price_per_million'
>;

type DeepPartial<T> = T extends readonly unknown[] ? T : T extends object ? { [K in keyof T]?: DeepPartial<T[K]> } : T;
export type SettingsPatch = DeepPartial<SaveAppConfig>;

interface ConfigState {
  config: AppConfig | null;
  dirty: boolean;
  settingsWorkspace: string;
  settingsSources: string[];
  settingsDiagnostics: string[];
  saveNotice: string;
  discardChanges: () => void;
  loading: boolean;
  saving: boolean;
  connectionStatus: 'unknown' | 'connected' | 'disconnected' | 'testing';
  hasWorkspaceConfig: boolean;

  // 操作
  loadConfig: (workingDirectory?: string) => Promise<void>;
  activateApiProfile: (id: string, workingDirectory?: string) => Promise<void>;
  saveConfig: (config: SaveAppConfig, scope?: 'user' | 'workspace') => Promise<void>;
  saveConfigPatch: (updates: SettingsPatch, workingDirectory?: string, options?: { silent?: boolean }) => Promise<void>;
  saveConfigToWorkspace: (config: SaveAppConfig) => Promise<void>;
  updateConfig: (updates: DeepPartial<AppConfig>) => void;
  testConnection: () => Promise<boolean>;
  // Phase 3: 子配置操作
  savePermissionPreset: (preset: string | null, sessionId?: string, workingDirectory?: string) => Promise<void>;
}

const defaultConfig: AppConfig = {
  api_key: '',
  base_url: 'https://api.anthropic.com',
  provider: 'anthropic',
  model: 'claude-sonnet-4-6',
  // Dark is the desktop-first default; users can still select light/system.
  theme: 'dark',
  max_tokens: 8192, // 与后端 poem_config::schema::DEFAULT_MAX_TOKENS 保持一致
  working_directory: '',
  default_work_directory: '',
  agent_display_names: {},
  plugin_marketplace_url: '',
  plugin_marketplace_public_key: '',
  attachment_access_restricted: true,
  auto_persist_always_allow_terminal_commands: true,
  permission_response_timeout_secs: null,
  skills: [],
  permission_rules: [],
  sandbox: {},
  agents: [],
  runtime_diagnostics: [],
  language: 'zh-CN',
};

function toSaveAppConfig(config: SaveAppConfig): SaveAppConfig {
  return {
    api_key: config.api_key,
    base_url: config.base_url,
    provider: config.provider,
    model: config.model,
    theme: config.theme,
    custom_reasoning_effort: config.custom_reasoning_effort ?? null,
    runtime_preferences: config.runtime_preferences ?? {},
    default_shell: config.default_shell ?? null,
    memory_mode: config.memory_mode ?? 'native',
    native_memory_enabled: config.native_memory_enabled ?? false,
    native_memory_directory: config.native_memory_directory ?? null,
    memory_local_services: config.memory_local_services ?? { erlang:false, java:false, neo4j:false, postgres:false, qdrant:false, rabbitmq:false, redis:false },
    memory_preference_dedup: config.memory_preference_dedup ?? false,
    memory_source_preferences: config.memory_source_preferences ?? false,
    memory_cross_session: config.memory_cross_session ?? true,
    memory_scheduler: config.memory_scheduler ?? null,
    memory_reader: config.memory_reader ?? null,
    memory_embedding:config.memory_embedding ?? null,
    memory_vector:config.memory_vector ?? null,
    appearance: config.appearance,
    max_tokens: config.max_tokens,
    working_directory: config.working_directory,
    default_work_directory: config.default_work_directory,
    agent_display_names: config.agent_display_names,
    plugin_marketplace_url: config.plugin_marketplace_url,
    plugin_marketplace_public_key: config.plugin_marketplace_public_key,
    attachment_access_restricted: config.attachment_access_restricted,
    auto_persist_always_allow_terminal_commands: config.auto_persist_always_allow_terminal_commands,
    permission_response_timeout_secs: config.permission_response_timeout_secs,
    sandbox: config.sandbox,
    language: config.language,
    temperature: config.temperature,
    top_p: config.top_p,
    timeout_ms: config.timeout_ms,
    retry_count: config.retry_count,
    retry_interval_ms: config.retry_interval_ms,
    proxy_url: config.proxy_url,
    input_price_per_million: config.input_price_per_million,
    output_price_per_million: config.output_price_per_million,
  };
}

type Patch = Record<string, unknown>;
interface Snapshot { config: AppConfig; workspace: string; sources: string[]; diagnostics?: string[]; has_workspace_config?: boolean }
const object = (value: unknown): value is Patch => Boolean(value) && typeof value === 'object' && !Array.isArray(value);
const equal = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
function merge(base: unknown, patch: unknown): unknown {
  if (!object(patch)) return patch;
  const result: Patch = object(base) ? { ...base } : {};
  for (const [key, value] of Object.entries(patch)) result[key] = key === 'sandbox' ? value : merge(result[key], value);
  return result;
}
function difference(base: unknown, value: unknown): unknown {
  if (equal(base, value)) return undefined;
  if (!object(value) || !object(base)) return value;
  const result: Patch = {};
  for (const [key, next] of Object.entries(value)) {
    const changed = difference(base[key], next);
    if (changed !== undefined) result[key] = key === 'sandbox' ? next : changed;
  }
  return Object.keys(result).length ? result : undefined;
}
function remainingDraft(draft: Patch, committed: Patch): Patch {
  const result = { ...draft };
  for (const [key, value] of Object.entries(committed)) {
    if (equal(result[key], value)) delete result[key];
    else if (key !== 'sandbox' && object(result[key]) && object(value)) {
      const nested = remainingDraft(result[key] as Patch, value);
      if (Object.keys(nested).length) result[key] = nested; else delete result[key];
    }
  }
  return result;
}
let saveQueue: Promise<void> = Promise.resolve();

// Keep in sync with api_profile_settings_updates in commands/config.rs. Profile
// selection replaces these fields together, including any older settings draft.
const API_PROFILE_KEYS = [
  'api_key', 'base_url', 'provider', 'model', 'max_tokens', 'temperature', 'top_p',
  'timeout_ms', 'retry_count', 'retry_interval_ms', 'proxy_url',
  'input_price_per_million', 'output_price_per_million',
] as const;

// Settings that are personal preferences rather than project policy. Implicit saves
// (theme toggle, model picker, ...) write them to the user file unless a scope is given.
// 必须与后端 FIELD_SCOPES 里的 UserOnly 保持一致（后端是权威，这里只负责保存前分流，避免整份配置保存时被拒）。
const USER_ONLY_KEYS = new Set([
  'api_key', 'base_url', 'provider', 'proxy_url', 'plugin_marketplace_url', 'plugin_marketplace_public_key',
  'default_work_directory', 'default_shell', 'working_directory', 'memory_local_services', 'memory_embedding',
  'memory_vector', 'memory_reader', 'memory_scheduler', 'native_memory_directory',
  'auto_persist_always_allow_terminal_commands', 'permission_rules', 'daily_stats', 'prompt_templates',
  'theme', 'language', 'appearance',
]);
// 后端对 sandbox 做深度合并（缺省的子键保留，null 删除）。UI 以"整块"编辑沙箱，
// 所以保存前要把"被删掉的子键"显式写成 null，否则"重置"和高级 JSON 编辑删不掉旧值。
function sandboxPatch(base: unknown, next: unknown): unknown {
  if (!object(next)) return next;
  const result: Patch = {};
  const previous = object(base) ? base : {};
  for (const key of Object.keys(previous)) if (!(key in next)) result[key] = null;
  for (const [key, value] of Object.entries(next)) result[key] = object(value) ? sandboxPatch(previous[key], value) : value;
  return result;
}
// 沙箱里工作区允许携带的子项（只能收紧）。其余子项都是 UserOnly，必须写用户级。
// 必须与后端 scope_registry.rs 里 sandbox.* 的 TightenOnly 登记一致。
// 注意：目前没有测试锁定这份清单与后端一致，后端注册表变化时需手工同步（待办）。
// 后端是权威：即使这里漏分流，后端也会拒绝把 UserOnly 子项写入工作区，不会静默放行。
const SANDBOX_WORKSPACE_PATHS = ['filesystem.denyRead', 'filesystem.denyWrite', 'permissionPreset'];
function splitSandbox(patch: unknown): { user: Patch; workspace: Patch } {
  const user: Patch = {};
  const workspace: Patch = {};
  const walk = (value: unknown, path: string[]) => {
    const dotted = path.join('.');
    if (SANDBOX_WORKSPACE_PATHS.includes(dotted)) return void put(workspace, path, value);
    if (object(value) && Object.keys(value).length) return void Object.entries(value).forEach(([key, child]) => walk(child, [...path, key]));
    put(user, path, value);
  };
  const put = (root: Patch, path: string[], value: unknown) => {
    let cursor = root;
    for (const key of path.slice(0, -1)) cursor = (cursor[key] = object(cursor[key]) ? cursor[key] : {}) as Patch;
    cursor[path[path.length - 1]] = value;
  };
  if (object(patch)) Object.entries(patch).forEach(([key, value]) => walk(value, [key]));
  return { user, workspace };
}
const implicitScope = (patch: Patch): 'user' | 'workspace' => {
  const keys = Object.keys(patch);
  return keys.length > 0 && keys.every(key => USER_ONLY_KEYS.has(key)) ? 'user' : 'workspace';
};

/**
 * The workspace the backend treats as "current": the session's working directory when a
 * session is open, otherwise the runtime directory. `config.working_directory` is only the
 * saved global default, so it must not be used to identify the active workspace.
 */
export const effectiveSettingsWorkspace = (): string => {
  const state = useConfigStore.getState();
  return state.settingsWorkspace || state.config?.working_directory || '';
};

export const useConfigStore = create<ConfigState>((set, get) => {
  let persisted: AppConfig | null = null;
  let loadRevision = 0;
  let writes = 0;
  let writeId = 0;
  const pendingWrites = new Map<number, { workspace: string; patch: Patch }>();
  const projections = new Map<string, RuntimeConfigProjection>();
  const drafts = new Map<string, Patch>();
  const draft = () => drafts.get(get().settingsWorkspace) || {};
  const loadSnapshot = async (workingDirectory = get().settingsWorkspace): Promise<Snapshot> => {
    const snapshot = await invoke<Snapshot>('get_settings_config', { workingDirectory: workingDirectory || null });
    let projection: RuntimeConfigProjection;
    try { projection = await invoke<RuntimeConfigProjection>('get_runtime_projection', { workingDirectory: snapshot.workspace }); }
    catch (reason) { projection = { skills: [], permission_rules: [], agents: [], diagnostics: [String(reason)] }; }
    const previous = projections.get(snapshot.workspace);
    const failed = Boolean(projection.diagnostics?.length) && !projection.capabilities;
    if (!failed) projections.set(snapshot.workspace, projection);
    return { ...snapshot, config: { ...defaultConfig, ...snapshot.config,
      skills: failed ? previous?.skills || [] : projection.skills || [],
      agents: failed ? previous?.agents || [] : projection.agents || [],
      // Editable permissions come from raw settings. A failed runtime snapshot
      // is never interpreted as a request to erase a policy domain.
      permission_rules: snapshot.config.permission_rules || [],
      runtime_capabilities: projection.capabilities,
      runtime_diagnostics: projection.diagnostics || [],
    } };
  };
  const accept = (snapshot: Snapshot) => {
    persisted = snapshot.config;
    const pending = drafts.get(snapshot.workspace) || {};
    set({ config: merge(snapshot.config, pending) as AppConfig, settingsWorkspace: snapshot.workspace,
      settingsDiagnostics: snapshot.diagnostics || [],
      settingsSources: snapshot.sources, hasWorkspaceConfig: snapshot.has_workspace_config ?? snapshot.sources.some(path => /[\\/]\.poem[\\/]settings(?:\.local)?\.json$/i.test(path)),
      dirty: Object.keys(pending).length > 0, connectionStatus: snapshot.config.api_key ? 'unknown' : 'disconnected' });
  };
  const enqueueAction = (workspace: string, action: () => Promise<{ path: string; application: string } | void>, patch: Patch = {}, scope: 'user' | 'workspace' = 'workspace', silent = false, requireReload = false) => {
    const id = ++writeId;
    pendingWrites.set(id, { workspace, patch });
    writes += 1; set({ saving: true });
    const request = saveQueue.then(async () => {
      const result = await action();
      drafts.set(workspace, remainingDraft(drafts.get(workspace) || {}, patch));
      let snapshot: Snapshot;
      try { snapshot = await loadSnapshot(workspace); }
      catch (reason) {
        if (requireReload) throw reason;
        if (get().settingsWorkspace === workspace) {
          if (persisted) persisted = merge(persisted, patch) as AppConfig;
          set({ config: persisted ? merge(persisted, draft()) as AppConfig : get().config, dirty: Object.keys(draft()).length > 0, saveNotice: translateCurrent("ui.text.fb0eb17becd2") });
        }
        showWarning(translateCurrent("ui.text.8acc8a0621e2", { p0: formatInvokeError(reason) }));
        return;
      }
      if (get().settingsWorkspace !== workspace || (snapshot.workspace !== workspace && snapshot.workspace !== patch.working_directory)) return;
      ++loadRevision; set({ loading: false });
      accept(snapshot);
      if (result) {
        const notice = translateCurrent("ui.text.347dbd61a9a0", { p0: result.path, p1: translateCurrent(result.application === 'restart' ? 'ui.save.restart' : 'ui.save.nextQuery') });
        set({ saveNotice: notice });
        showSuccess(notice);
      }
      if (scope === 'user' && Object.entries(patch).some(([key, value]) => difference((snapshot.config as unknown as Patch)[key], merge((snapshot.config as unknown as Patch)[key], value)) !== undefined)) {
        set({ saveNotice: translateCurrent("ui.text.73f37d34bdee") });
        showWarning(translateCurrent("ui.text.73f37d34bdee"));
      }
    });
    saveQueue = request.catch(() => undefined);
    return request.catch(reason => { if (silent) console.warn('[config-store] background settings write failed (not shown in UI):', formatInvokeError(reason)); else showError(formatInvokeError(reason)); throw reason; })
      .finally(() => { pendingWrites.delete(id); writes -= 1; set({ saving: writes > 0 }); });
  };
  const enqueue = (patch: Patch, scope: 'user' | 'workspace' = 'workspace', workingDirectory?: string, silent = false): Promise<void> => {
    const workspace = workingDirectory || get().settingsWorkspace || persisted?.working_directory || get().config?.working_directory || '';
    const localServices = patch.memory_local_services;
    const defaultDirectory = patch.default_work_directory;
    if ((localServices !== undefined || defaultDirectory !== undefined) && Object.keys(patch).length > 1) {
      const { memory_local_services: _services, default_work_directory: _directory, ...rest } = patch;
      return (async () => {
        if (localServices !== undefined) await enqueue({ memory_local_services: localServices }, 'user', workspace, silent);
        if (defaultDirectory !== undefined) await enqueue({ default_work_directory: defaultDirectory }, 'user', workspace, silent);
        if (Object.keys(rest).length) await enqueue(rest, scope, workspace, silent);
      })();
    }
    if (localServices !== undefined || defaultDirectory !== undefined) scope = 'user';
    if (!Object.keys(patch).length) return Promise.resolve();
    return enqueueAction(workspace, () => invoke('patch_settings', { updates: patch, scope, workingDirectory: workspace }), patch, scope, silent);
  };
  const commit = (requested: SaveAppConfig, scope: 'user' | 'workspace') => {
    // Save only edits. Promoting the entire merged snapshot also copied API
    // credentials, workspace policy and invalid unrelated fields into user defaults.
    const explicit = difference(toSaveAppConfig((get().config || defaultConfig) as SaveAppConfig), toSaveAppConfig(requested)) || {};
    const all = merge(draft(), explicit) as Patch;
    if (all.sandbox !== undefined) all.sandbox = sandboxPatch(persisted?.sandbox, all.sandbox) as Patch;
    if (!Object.keys(all).length) { showSuccess('没有需要保存的改动'); return Promise.resolve(); }
    if (scope !== 'workspace') return enqueue(all, scope);
    return enqueueWorkspaceSplit(all);
  };
  // 保存到工作区时，UserOnly 字段（凭据、主题、语言、沙箱的 UserOnly 子项等）仍写用户级，其余才写工作区；后端不会拆分混合请求。
  const enqueueWorkspaceSplit = (all: Patch, workingDirectory?: string, silent = false) => {
    // Capture once: a session switch while the user write is pending must not
    // redirect the remaining model/policy write to another workspace.
    const workspace = workingDirectory || get().settingsWorkspace || persisted?.working_directory || get().config?.working_directory || '';
    const userPatch: Patch = {};
    const workspacePatch: Patch = {};
    for (const [key, value] of Object.entries(all)) {
      if (key === 'sandbox') {
        const split = splitSandbox(value);
        if (Object.keys(split.user).length) userPatch.sandbox = split.user;
        if (Object.keys(split.workspace).length) workspacePatch.sandbox = split.workspace;
      } else (USER_ONLY_KEYS.has(key) ? userPatch : workspacePatch)[key] = value;
    }
    return (async () => {
      if (Object.keys(userPatch).length) await enqueue(userPatch, 'user', workspace, silent);
      if (Object.keys(workspacePatch).length) await enqueue(workspacePatch, 'workspace', workspace, silent);
    })();
  };
  return {
    config: null, dirty: false, settingsWorkspace: '', settingsSources: [], settingsDiagnostics: [], saveNotice: '', loading: false, saving: false,
    connectionStatus: 'unknown', hasWorkspaceConfig: false,
    loadConfig: async (workingDirectory) => {
      const revision = ++loadRevision; set({ loading: true });
      try { const snapshot = await loadSnapshot(workingDirectory); if (revision === loadRevision) accept(snapshot); }
      catch (reason) { showError(formatInvokeError(reason)); throw reason; }
      finally { if (revision === loadRevision) set({ loading: false }); }
    },
    activateApiProfile: (id, workingDirectory) => {
      const workspace = workingDirectory || get().settingsWorkspace || get().config?.working_directory || '';
      const patch: Patch = {};
      return enqueueAction(workspace, async () => {
        const previousDraft = drafts.get(workspace) || {};
        const profileDraft = Object.fromEntries(API_PROFILE_KEYS.filter(key => key in previousDraft).map(key => [key, previousDraft[key]]));
        const activated = await invoke<BaseAppConfig>('activate_api_profile', {
          id, workingDirectory: workspace, scope: 'workspace',
        });
        for (const key of API_PROFILE_KEYS) patch[key] = activated[key];
        // Explicit selection supersedes old API drafts, while edits made during
        // activation and unrelated settings remain intact. Reload is mandatory:
        // callers must not publish a selection with stale credentials.
        drafts.set(workspace, remainingDraft(drafts.get(workspace) || {}, profileDraft));
      }, patch, 'workspace', false, true);
    },
    discardChanges: () => {
      drafts.delete(get().settingsWorkspace);
      if (persisted) { set({ config: persisted, dirty: false }); applyTheme(persisted.theme); applyAppearance(persisted.appearance); }
    },
    saveConfigPatch: (updates, workingDirectory, options) => {
      const silent = Boolean(options?.silent);
      if (workingDirectory) return enqueueWorkspaceSplit(updates as Patch, workingDirectory, silent);
      const patch: Patch = {};
      for (const [key, value] of Object.entries(updates)) {
        if (key === 'sandbox') patch[key] = sandboxPatch((get().config as unknown as Patch | null)?.sandbox, value);
        else if (object(value)) {
          const changed = difference((get().config as unknown as Patch | null)?.[key], value);
          patch[key] = changed === undefined ? draft()[key] ?? value : changed;
        } else patch[key] = value;
      }
      const scope = implicitScope(patch);
      return scope === 'workspace' ? enqueueWorkspaceSplit(patch, undefined, silent) : enqueue(patch, scope, undefined, silent);
    },
    saveConfig: (config, scope = 'workspace') => commit(config, scope),
    saveConfigToWorkspace: config => commit(config, 'workspace'),
    updateConfig: updates => {
      const current = get().config || defaultConfig;
      const config = merge(current, updates) as AppConfig;
      let baseline: unknown = persisted || defaultConfig;
      for (const pending of pendingWrites.values()) if (pending.workspace === get().settingsWorkspace) baseline = merge(baseline, pending.patch);
      drafts.set(get().settingsWorkspace, (difference(baseline, config) || {}) as Patch);
      if ('theme' in updates || 'appearance' in updates) { applyTheme(config.theme); applyAppearance(config.appearance); }
      set({ config, dirty: Object.keys(draft()).length > 0, saveNotice: '' });
    },
    testConnection: async () => {
      const config = get().config; if (!config?.api_key) return false;
      set({ connectionStatus: 'testing' });
      try { await invoke('test_api_connection', { apiKey: config.api_key, baseUrl: config.base_url, provider: config.provider || 'auto', model: config.model }); set({ connectionStatus: 'connected' }); return true; }
      catch (reason) { showError(formatInvokeError(reason)); set({ connectionStatus: 'disconnected' }); return false; }
    },
    savePermissionPreset: (preset, sessionId, workingDirectory) => {
      const workspace = workingDirectory || get().settingsWorkspace || get().config?.working_directory || '';
      return enqueueAction(workspace, () => invoke<void>('set_permission_preset', { preset, sessionId, workingDirectory: workspace }));
    },
  };
});
