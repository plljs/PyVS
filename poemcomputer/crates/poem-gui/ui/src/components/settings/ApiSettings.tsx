import { SettingsFieldHelp } from './SettingsFieldHelp';
import { PluginSlot } from '../plugins/PluginSlot';
import { useEffect, useMemo, useState, useRef } from 'react';
import type { ReactNode } from 'react';
import {
  Check,
  X,
  ChevronDown,
  Cpu,
  Eye,
  EyeOff,
  Layers,
  Pencil,
  Plus,
  Trash2,
  Wifi,
  Boxes,
  Globe,
  MessageSquare,
  Image as ImageIcon,
  Film,
  Mic,
  Database,
  Settings2,
  Hash,
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { useConfigStore } from '../../stores/useConfigStore';
import type { BaseAppConfig } from '../../stores/useConfigStore';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';
import { useUIStore } from '../../stores/useUIStore';
import { registerApiProfileSaveHandler } from './apiProfileSaveRegistry';

type ApiProfile = {
  id: string;
  name: string;
  api_key: string;
  base_url: string;
  provider: string;
  model: string;
  enabled: boolean;
  models: string[];
  kind: 'text' | 'image' | 'video' | 'vision' | 'audio' | 'database' | 'agent' | 'both';
  max_tokens: number;
  temperature?: number;
  top_p?: number;
  timeout_ms?: number;
  retry_count?: number;
  retry_interval_ms?: number;
  proxy_url?: string;
  input_price_per_million?: number;
  output_price_per_million?: number;
  created_at?: number;
  updated_at?: number;
  model_settings?: Record<string, ApiModelSettings>;
};

type ApiModelSettings = {
  image_input?: boolean;
  audio_input?: boolean;
  vision_fallback_profile_id?: string;
  audio_fallback_profile_id?: string;
  context_window?: number;
  max_tokens?: number;
  temperature?: number;
  top_p?: number;
  input_price_per_million?: number;
  output_price_per_million?: number;
};

type ModelsDevModel = {
  id?: string;
  name?: string;
  limit?: { context?: number; output?: number };
  cost?: { input?: number; output?: number };
  modalities?: { input?: string[]; output?: string[] };
  attachment?: boolean;
};

const MODELS_DEV_URL = 'https://models.dev/api.json';
const MODELS_DEV_CACHE_KEY = 'poem.models-dev.api.v1';
const MODELS_DEV_TTL_MS = 7 * 24 * 60 * 60 * 1000;

function normalizeModelName(value: string): string {
  return value.toLowerCase().replace(/[^a-z0-9]/g, '');
}

function findModelsDevModel(catalog: Record<string, { id?: string; name?: string; models?: Record<string, ModelsDevModel> }>, provider: string, input: string): ModelsDevModel | null {
  const wanted = normalizeModelName(input);
  if (!wanted) return null;
  const candidates: { providerId: string; modelId: string; model: ModelsDevModel }[] = [];
  for (const [providerId, entry] of Object.entries(catalog)) {
    const providerText = `${providerId} ${entry.id || ''} ${entry.name || ''}`.toLowerCase();
    const normalizedProvider = provider.toLowerCase().replace(/[^a-z0-9]/g, '');
    const normalizedEntry = providerText.replace(/[^a-z0-9]/g, '');
    if (!normalizedProvider || normalizedEntry.includes(normalizedProvider) || normalizedProvider.includes(providerId.toLowerCase().replace(/[^a-z0-9]/g, ''))) {
      for (const [modelId, model] of Object.entries(entry.models || {})) candidates.push({ providerId, modelId, model });
    }
  }
  if (!candidates.length) {
    for (const [providerId, entry] of Object.entries(catalog)) {
      for (const [modelId, model] of Object.entries(entry.models || {})) candidates.push({ providerId, modelId, model });
    }
  }
  let best: { model: ModelsDevModel; score: number } | null = null;
  for (const candidate of candidates) {
    const model = { ...candidate.model, id: candidate.model.id || candidate.modelId };
    const names = [candidate.modelId, model.id, model.name].filter(Boolean) as string[];
    for (const name of names) {
      const normalized = normalizeModelName(name);
      let score = normalized === wanted ? 1 : 0;
      if (!score && (normalized.includes(wanted) || wanted.includes(normalized))) score = Math.min(normalized.length, wanted.length) / Math.max(normalized.length, wanted.length) * 0.95;
      if (!score) continue;
      if (!best || score > best.score) best = { model, score };
    }
  }
  return best && best.score >= 0.72 ? best.model : null;
}

type ApiKind = ApiProfile['kind'];

const API_KINDS: { value: ApiKind; label: string; icon: ReactNode; desc: string; tone: string }[] = [
  { value: 'text', label: '文本生成', icon: <MessageSquare className="h-4 w-4" />, desc: '对话、写作、代码等文本任务', tone: '#16a36a' },
  { value: 'image', label: '图像生成', icon: <ImageIcon className="h-4 w-4" />, desc: '图像生成与编辑', tone: '#f59e0b' },
  { value: 'video', label: '视频生成', icon: <Film className="h-4 w-4" />, desc: '视频生成与编辑', tone: '#8b5cf6' },
  { value: 'vision', label: '视觉识别', icon: <Database className="h-4 w-4" />, desc: '图像描述、OCR、视觉问答', tone: '#3b82f6' },
  { value: 'audio', label: '语音转写', icon: <Mic className="h-4 w-4" />, desc: '兼容 /audio/transcriptions 的识别 API，供聊天音频兜底', tone: '#ec4899' },
  { value: 'both', label: '双模态', icon: <Settings2 className="h-4 w-4" />, desc: '文本+图像/视频等组合', tone: '#1685d1' },
];

const emptyProfile = (): ApiProfile => ({
  id: '',
  name: '',
  api_key: '',
  base_url: 'https://api.openai.com/v1',
  provider: 'openai',
  model: 'gpt-4o-mini',
  enabled: true,
  models: ['gpt-4o-mini'],
  kind: 'text',
  max_tokens: 8192,
  model_settings: {},
});

type OptionalNumberKey =
  | 'temperature'
  | 'top_p'
  | 'timeout_ms'
  | 'retry_count'
  | 'retry_interval_ms'
  | 'input_price_per_million'
  | 'output_price_per_million';

/** 已知厂商分组：按 provider / base_url 关键字归类，未知一律归入自定义供应商。 */
const BUILTIN_GROUPS: { label: string; match: (p: ApiProfile) => boolean }[] = [
  { label: '智谱', match: (p) => /bigmodel|zhipu|glm/i.test(`${p.provider} ${p.base_url} ${p.model}`) },
  { label: 'OpenAI', match: (p) => /openai|api\.openai/i.test(`${p.provider} ${p.base_url}`) },
  { label: 'Anthropic', match: (p) => /anthropic|claude/i.test(`${p.provider} ${p.base_url} ${p.model}`) },
  { label: 'DeepSeek', match: (p) => /deepseek/i.test(`${p.provider} ${p.base_url} ${p.model}`) },
];

function groupLabel(profile: ApiProfile): string {
  return BUILTIN_GROUPS.find((g) => g.match(profile))?.label || '自定义供应商';
}

export function ApiSettings() {
  const { config, settingsWorkspace } = useConfigStore();
  const { addToast } = useUIStore();
  const { t } = useI18n();
  const [profiles, setProfiles] = useState<ApiProfile[]>([]);
  const [selectedProfile, setSelectedProfile] = useState<string | null>(null);
  const [editingProfile, setEditingProfile] = useState<ApiProfile | null>(null);
  const [profileBusy, setProfileBusy] = useState(false);
  const [testingProfile, setTestingProfile] = useState<string | null>(null);
  const [showKey, setShowKey] = useState(false);
  const [activeProfileId, setActiveProfileId] = useState<string | null>(null);
  const [modelEditor, setModelEditor] = useState<string | null>(null);
  const [modelsDevLoading, setModelsDevLoading] = useState(false);
  const [enableRequiredDialog, setEnableRequiredDialog] = useState(false);

  const profileReadRevision = useRef(0);
  const profileWorkspace = useRef(settingsWorkspace);

  const loadProfiles = async () => {
    const revision = ++profileReadRevision.current;
    const workspace = useConfigStore.getState().settingsWorkspace;
    try {
      const result = await invoke<ApiProfile[]>('list_api_profiles');
      if (revision !== profileReadRevision.current || useConfigStore.getState().settingsWorkspace !== workspace) return;
      setProfiles(result);
      window.dispatchEvent(new CustomEvent('poem:api-profiles-updated'));
      const active =
        result.find((p) => p.base_url === config?.base_url && p.provider === config?.provider && p.model === config?.model && p.api_key === config?.api_key);
      setActiveProfileId(active?.id || null);
      const selected = active || result[0];
      setSelectedProfile(current => current ?? selected?.id ?? null);
      setEditingProfile(current => current ?? (selected ? { ...selected } : null));
      setEnableRequiredDialog(result.length > 0 && !result.some(profile => profile.enabled));
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    }
  };

  useEffect(() => {
    if (profileWorkspace.current !== settingsWorkspace) {
      profileWorkspace.current = settingsWorkspace;
      setEditingProfile(null); setSelectedProfile(null); setActiveProfileId(null);
    }
    void loadProfiles();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settingsWorkspace, config?.base_url, config?.provider, config?.model, config?.api_key]);

  const profileDirty = Boolean(editingProfile && (!editingProfile.id || JSON.stringify(editingProfile) !== JSON.stringify(profiles.find(profile => profile.id === editingProfile.id))));
  const validateProfile = () => {
    if (!editingProfile) return;
    if (!editingProfile.name.trim() || !editingProfile.base_url.trim() || !editingProfile.api_key.trim() || editingProfile.models.some(model => !model.trim())) {
      throw new Error(t('settings.persistence.profileInvalid'));
    }
  };
  useEffect(() => registerApiProfileSaveHandler(async context => {
    if (profileDirty) await saveProfile(context?.scope);
  }, {
    dirty: profileDirty,
    busy: profileBusy,
    validate: validateProfile,
    discard: () => { const baseline = profiles.find(profile => profile.id === editingProfile?.id); setEditingProfile(baseline ? {...baseline} : null); setSelectedProfile(baseline?.id ?? null); },
  }), [editingProfile, activeProfileId, profiles, profileDirty, profileBusy]);

  const groupedProfiles = useMemo(() => {
    const groups: Record<string, ApiProfile[]> = {};
    for (const p of profiles) {
      const label = groupLabel(p);
      (groups[label] ||= []).push(p);
    }
    return groups;
  }, [profiles]);

  const selectProvider = async (profile: ApiProfile) => {
    if (profile.id === editingProfile?.id) return;
    if (profileBusy) return;
    if (profileDirty) {
      try {
        await saveProfile();
      } catch {
        // saveProfile already reports the validation or persistence error. Keep
        // the current editor open so none of the user's changes are discarded.
        return;
      }
    }
    setSelectedProfile(profile.id);
    setEditingProfile({ ...profile });
    setShowKey(false);
  };

  const updateProfile = (updates: Partial<ApiProfile>) => {
    if (editingProfile) setEditingProfile({ ...editingProfile, ...updates });
  };

  const updateProfileOptionalNumber = (field: OptionalNumberKey, raw: string) => {
    if (!editingProfile) return;
    const trimmed = raw.trim();
    if (trimmed === '') {
      updateProfile({ [field]: undefined } as Partial<ApiProfile>);
      return;
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) return;
    const integerField = field === 'timeout_ms' || field === 'retry_count' || field === 'retry_interval_ms';
    const value = integerField ? Math.max(0, Math.round(parsed)) : Math.max(0, parsed);
    updateProfile({ [field]: value } as Partial<ApiProfile>);
  };

  const profileModels = editingProfile
    ? (editingProfile.models?.length ? editingProfile.models : (editingProfile.model ? [editingProfile.model] : ['']))
    : [];
  const editingModel = modelEditor || editingProfile?.model || profileModels.find(Boolean) || '';
  const editingModelSettings = editingProfile?.model_settings?.[editingModel] || {};

  const updateModelSettings = (updates: Partial<ApiModelSettings>) => {
    if (!editingProfile || !editingModel) return;
    updateProfile({
      model_settings: {
        ...(editingProfile.model_settings || {}),
        [editingModel]: { ...editingModelSettings, ...updates },
      },
    });
  };

  const updateModelAt = (index: number, value: string) => {
    if (!editingProfile) return;
    const models = [...profileModels];
    models[index] = value;
    updateProfile({ models, model: models.find((item) => item.trim())?.trim() || '' });
  };

  const autofillModelSettings = async (modelName: string, force = false) => {
    if (!editingProfile || !modelName.trim()) return;
    const savedSettings = editingProfile.model_settings?.[modelName] || {};
    const needsLookup = force || Object.keys(savedSettings).length === 0;
    if (!needsLookup) return;
    const profileAtRequest = editingProfile;
    setModelsDevLoading(true);
    try {
      let catalog: Record<string, { models?: Record<string, ModelsDevModel> }> | null = null;
      try {
        const cached = localStorage.getItem(MODELS_DEV_CACHE_KEY);
        if (cached) {
          const parsed = JSON.parse(cached) as { fetchedAt?: number; data?: typeof catalog };
          if (parsed.fetchedAt && parsed.data && Date.now() - parsed.fetchedAt < MODELS_DEV_TTL_MS) catalog = parsed.data;
        }
      } catch { /* ignore malformed browser cache */ }
      if (!catalog) {
        const response = await fetch(MODELS_DEV_URL, { headers: { Accept: 'application/json' } });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        catalog = await response.json() as typeof catalog;
        try { localStorage.setItem(MODELS_DEV_CACHE_KEY, JSON.stringify({ fetchedAt: Date.now(), data: catalog })); } catch { /* cache is optional */ }
      }
      const matched = findModelsDevModel(catalog!, profileAtRequest.provider, modelName);
      if (!matched) return;
      const updates: Partial<ApiModelSettings> = {};
      if (savedSettings.context_window == null && matched.limit?.context) updates.context_window = matched.limit.context;
      if (savedSettings.max_tokens == null && matched.limit?.output) updates.max_tokens = matched.limit.output;
      if (savedSettings.input_price_per_million == null && matched.cost?.input != null) updates.input_price_per_million = matched.cost.input;
      if (savedSettings.output_price_per_million == null && matched.cost?.output != null) updates.output_price_per_million = matched.cost.output;
      const modalities = matched.modalities?.input || [];
      if (savedSettings.image_input == null && modalities.includes('image')) updates.image_input = true;
      if (savedSettings.audio_input == null && modalities.includes('audio')) updates.audio_input = true;
      if (Object.keys(updates).length) setEditingProfile(current => {
        if (current !== profileAtRequest) return current;
        return { ...current, model_settings: { ...current.model_settings,
          [modelName]: { ...current.model_settings?.[modelName], ...updates } } };
      });
    } catch (error) {
      console.warn('[models.dev] automatic model metadata lookup failed', error);
    } finally {
      setModelsDevLoading(false);
    }
  };

  const addModel = () => {
    if (!editingProfile) return;
    updateProfile({ models: [...profileModels, ''] });
  };

  const removeModelAt = (index: number) => {
    if (!editingProfile) return;
    const models = profileModels.filter((_, itemIndex) => itemIndex !== index);
    updateProfile({ models, model: models.find((item) => item.trim())?.trim() || '' });
  };

  const saveProfile = async (activationScope: 'user' | 'workspace' = 'workspace') => {
    if (!editingProfile) return;
    if (!editingProfile.name.trim() || !editingProfile.base_url.trim() || !editingProfile.api_key.trim()) {
      addToast({ type: 'warning', message: '请填写供应商名称、Base URL 和 API Key' });
      throw new Error('供应商配置未保存：请补全必填字段并删除空白模型项');
    }
    const profileToSave: ApiProfile = {
      ...editingProfile,
      name: editingProfile.name.trim(),
      base_url: editingProfile.base_url.trim(),
      provider: editingProfile.provider.trim() || 'openai',
      model: editingProfile.model.trim(),
      models: [...new Set((editingProfile.models || []).map((model) => model.trim()).filter(Boolean))],
      max_tokens: Math.max(1, Number(editingProfile.max_tokens) || 8192),
      model_settings: Object.fromEntries(Object.entries(editingProfile.model_settings || {}).filter(([model]) => model.trim())),
    };
    // An empty row is a normal intermediate state while adding models. Never
    // report success while silently discarding a model the user intended to add.
    if (editingProfile.models.some((model) => !model.trim())) {
      addToast({ type: 'warning', message: '请填写或删除模型列表中的空白项后再保存' });
      throw new Error('供应商配置未保存：请补全必填字段并删除空白模型项');
    }
    const workspace = useConfigStore.getState().settingsWorkspace || config?.working_directory;
    const wasActive = Boolean(profileToSave.id && activeProfileId === profileToSave.id);
    setProfileBusy(true);
    try {
      const saved = await invoke<ApiProfile>('save_api_profile', { profile: profileToSave });
      ++profileReadRevision.current;
      let applied = false;
      if (wasActive) {
        await invoke<BaseAppConfig>('activate_api_profile', { id: saved.id, workingDirectory: workspace, scope: activationScope });
        await useConfigStore.getState().loadConfig();
        if (useConfigStore.getState().settingsWorkspace === workspace) {
          const effective = useConfigStore.getState().config;
          applied = effective?.api_key === saved.api_key && effective?.base_url === saved.base_url && effective?.model === saved.model && effective?.provider === saved.provider;
          setActiveProfileId(applied ? saved.id : null);
        }
      }
      setProfiles((items) =>
        items.some((item) => item.id === saved.id)
          ? items.map((item) => (item.id === saved.id ? saved : item))
          : [...items, saved],
      );
      setSelectedProfile(current => current === editingProfile.id || (!editingProfile.id && current === null) ? saved.id : current);
      setEditingProfile(current => current === editingProfile ? { ...saved } : current);
      setEnableRequiredDialog(!profiles.some(item => item.enabled || item.id === saved.id && saved.enabled));
      if (wasActive && !applied) addToast({type:'warning',message:t('settings.persistence.profileShadowed')});
      else addToast({ type: 'success', message: wasActive ? '供应商配置已保存并立即生效' : '供应商配置已保存' });
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
      throw error;
    } finally {
      setProfileBusy(false);
    }
  };

  const deleteProfile = async (id: string) => {
    if (!id) {
      setEditingProfile(null);
      setSelectedProfile(null);
      return;
    }
    setProfileBusy(true);
    try {
      await invoke('delete_api_profile', { id });
      ++profileReadRevision.current;
      setProfiles(current => current.filter(item => item.id !== id));
      setSelectedProfile(current => current === id ? null : current);
      setEditingProfile(current => current?.id === id ? null : current);
      setActiveProfileId(current => current === id ? null : current);
      addToast({ type: 'success', message: '供应商配置已删除' });
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally {
      setProfileBusy(false);
    }
  };

  const activateProfile = async (profile: ApiProfile) => {
    if (profileDirty) {
      if (editingProfile?.id !== profile.id) { addToast({type:'warning', message:t('settings.persistence.finishProfile')}); return; }
      try { await saveProfile(); } catch { return; }
    }
    if (!profile.id) {
      addToast({ type: 'warning', message: '请先保存供应商配置后再启用' });
      return;
    }
    const workspace = useConfigStore.getState().settingsWorkspace || config?.working_directory;
    setProfileBusy(true);
    try {
      await invoke<BaseAppConfig>('activate_api_profile', { id: profile.id, workingDirectory: workspace });
      await useConfigStore.getState().loadConfig();
      if (useConfigStore.getState().settingsWorkspace === workspace) {
        setSelectedProfile(profile.id);
        setActiveProfileId(profile.id);
      }
      setProfiles(current => current.map(item => item.id === profile.id ? { ...item, enabled: true } : item));
      setEditingProfile(current => current?.id === profile.id ? { ...current, enabled: true } : current);
      setEnableRequiredDialog(false);
      addToast({ type: 'success', message: `已启用 ${profile.name}` });
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally {
      setProfileBusy(false);
    }
  };

  const toggleProfileEnabled = async (enabled: boolean) => {
    if (!editingProfile?.id) return;
    if (profileDirty) {
      if (enabled) {
        try { await saveProfile(); } catch { return; }
      } else {
        addToast({ type: 'warning', message: '请先保存当前修改，再禁用供应商' });
        return;
      }
    }
    setProfileBusy(true);
    try {
      const updated = await invoke<ApiProfile>('set_api_profile_enabled', { id: editingProfile.id, enabled });
      setProfiles(current => current.map(item => item.id === updated.id ? updated : item));
      setEditingProfile(current => current?.id === updated.id ? updated : current);
      if (!enabled && activeProfileId === updated.id) {
        const workspace = useConfigStore.getState().settingsWorkspace || config?.working_directory;
        await useConfigStore.getState().saveConfigPatch({ api_key: '', base_url: '', provider: '', model: '' }, workspace);
        setActiveProfileId(null);
      }
      setEnableRequiredDialog(!profiles.some(item => item.enabled || item.id === updated.id && enabled));
      addToast({ type: 'success', message: enabled ? `已启用 ${updated.name}` : `已禁用 ${updated.name}` });
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally {
      setProfileBusy(false);
    }
  };

  const testProfile = async (profile: ApiProfile) => {
    if (!profile.api_key.trim() || !profile.base_url.trim()) {
      addToast({ type: 'warning', message: '请先填写 Base URL 和 API Key' });
      return;
    }
    setTestingProfile(profile.id || 'editing');
    try {
      await invoke<string>('test_api_connection', {
        apiKey: profile.api_key,
        baseUrl: profile.base_url,
        provider: profile.provider || 'auto',
        model: profile.model,
        profileId: profile.id,
      });
      addToast({ type: 'success', message: '连接测试成功' });
    } catch (error) {
      addToast({ type: 'error', message: `连接测试失败：${formatInvokeError(error)}` });
    } finally {
      setTestingProfile(null);
    }
  };

  const startNewProvider = async () => {
    if (profileBusy) return;
    if (profileDirty) {
      try {
        await saveProfile();
      } catch {
        // Keep the current editor open when autosave fails.
        return;
      }
    }
    setSelectedProfile(null);
    setEditingProfile(emptyProfile());
    setShowKey(false);
  };

  const isActive = Boolean(editingProfile?.id && editingProfile.enabled);

  return (
    <div className="flex h-[min(760px,calc(100vh-140px))] min-h-[520px] flex-col">
      {/* 顶部说明 */}
      <div className="flex shrink-0 items-center gap-2 pb-3">
        <p className="min-w-0 flex-1 truncate text-xs" style={{ color: 'var(--color-text-secondary)' }}>管理自定义模型供应商，配置后可在聊天时选择使用。</p>
        <SettingsFieldHelp helpId="ApiSettings:action0" choice><button type="button" className="interactive-icon ml-auto rounded-md p-1.5" onClick={() => void loadProfiles()} title="刷新">
          <Boxes className="h-4 w-4" style={{ color: 'var(--color-text-secondary)' }} />
        </button></SettingsFieldHelp>
      </div>

      <div className="flex min-h-0 flex-1">
        {/* 左侧供应商导航 */}
        <aside className="flex w-[220px] shrink-0 flex-col border-r pr-2" style={{ borderColor: 'var(--color-border)' }}>
          <div className="min-h-0 flex-1 overflow-y-auto p-2">
            {Object.entries(groupedProfiles).map(([label, items]) => (
              <div key={label} className="mb-3">
                <div className="px-2 py-1 text-[11px] font-medium uppercase tracking-wide" style={{ color: 'var(--color-text-secondary)' }}>{label}</div>
                <div className="space-y-0.5">
                  {items.map((p) => {
                    const active = selectedProfile === p.id;
                    const kindInfo = API_KINDS.find((k) => k.value === p.kind) || API_KINDS[0];
                    return (
                      <button key={p.id} type="button" onClick={() => selectProvider(p)} className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-sm transition-fast" style={{ backgroundColor: active ? 'color-mix(in srgb, var(--color-accent) 12%, transparent)' : 'transparent', color: active ? 'var(--color-accent)' : 'var(--color-text-primary)' }}>
                        <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded" style={{ backgroundColor: kindInfo.tone, color: 'white' }}>{kindInfo.icon}</span>
                        <span className="truncate">{p.name}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            ))}
            {profiles.length === 0 && !editingProfile && (
              <p className="px-2 py-4 text-center text-xs" style={{ color: 'var(--color-text-secondary)' }}>暂无供应商，点击下方按钮添加。</p>
            )}
          </div>
          <PluginSlot name="settings.api.sidebar.footer" onDone={() => void loadProfiles()} className="shrink-0 border-t px-4 py-3" style={{ borderColor: 'var(--color-border)' }} />
          <SettingsFieldHelp helpId="ApiSettings:action2" choice><button type="button" onClick={startNewProvider} className="flex shrink-0 items-center gap-1.5 border-t px-4 py-3 text-sm font-medium transition-fast" style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-primary)' }}>
            <Plus className="h-4 w-4" /> 添加供应商
          </button></SettingsFieldHelp>
        </aside>

        {/* 右侧主编辑面板 */}
        <main className="min-w-0 flex-1 overflow-y-auto">
          {editingProfile ? (
            <div className="p-5">
              {/* 供应商头部 */}
              <div className="flex flex-wrap items-center justify-between gap-3 border-b pb-4" style={{ borderColor: 'var(--color-border)' }}>
                <div className="flex items-center gap-2">
                  <span className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{editingProfile.name || '新建供应商'}</span>
                  <Pencil className="h-4 w-4" style={{ color: 'var(--color-text-secondary)' }} />
                </div>
                <div className="flex items-center gap-3">
                  {isActive ? (
                    <>
                      <span className="inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-xs font-medium" style={{ backgroundColor: 'color-mix(in srgb, var(--color-success) 16%, transparent)', color: 'var(--color-success)' }}>
                        <span className="h-1.5 w-1.5 rounded-full" style={{ backgroundColor: 'var(--color-success)' }} />已启用
                      </span>
                      <SettingsFieldHelp helpId="ApiSettings:disable" choice><button type="button" disabled={profileBusy} onClick={() => void toggleProfileEnabled(false)} className="inline-flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs font-medium transition-fast disabled:opacity-50" style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-secondary)' }}><X className="h-3.5 w-3.5" />禁用</button></SettingsFieldHelp>
                    </>
                  ) : (
                    <SettingsFieldHelp helpId="ApiSettings:enable" choice><button type="button" onClick={() => void activateProfile(editingProfile)} disabled={profileBusy || !editingProfile.id} title={!editingProfile.id ? '保存后将自动启用' : undefined} className="inline-flex items-center gap-1.5 rounded-lg border px-3 py-1.5 text-xs font-medium transition-fast disabled:opacity-50" style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-primary)' }}>
                      <Check className="h-3.5 w-3.5" />{editingProfile.enabled && !editingProfile.id ? '保存后启用' : '启用'}
                    </button></SettingsFieldHelp>
                  )}
                  <SettingsFieldHelp helpId="ApiSettings:action3" choice><button type="button" onClick={() => void deleteProfile(editingProfile.id)} disabled={profileBusy} className="interactive-icon rounded-md p-2 disabled:opacity-50" title="删除供应商">
                    <Trash2 className="h-4 w-4" style={{ color: 'var(--color-danger)' }} />
                  </button></SettingsFieldHelp>
                </div>
              </div>

              {/* 核心配置表单 */}
              <div className="mt-5 space-y-5">
                <FormField label="供应商名称">
                  <SettingsFieldHelp helpId="ApiSettings:0"><input className="themed-input w-full rounded-lg border px-3 py-2.5 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingProfile.name} onChange={(e) => updateProfile({ name: e.target.value })} placeholder="例如：我的 OpenAI" autoFocus={!editingProfile.id} /></SettingsFieldHelp>
                </FormField>

                <FormField label="Base URL">
                  <div className="relative">
                    <Globe className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2" style={{ color: 'var(--color-text-secondary)' }} />
                    <SettingsFieldHelp helpId="ApiSettings:1"><input className="themed-input w-full rounded-lg border py-2.5 pl-9 pr-3 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingProfile.base_url} onChange={(e) => updateProfile({ base_url: e.target.value })} placeholder="https://api.supxh.xin/v1" /></SettingsFieldHelp>
                  </div>
                </FormField>

                <FormField label="API 格式">
                  <div className="relative">
                    <SettingsFieldHelp helpId="ApiSettings:2"><select className="themed-input w-full appearance-none rounded-lg border py-2.5 pl-3 pr-9 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingProfile.provider} onChange={(e) => updateProfile({ provider: e.target.value })}>
                      <option value="openai">兼容供应商 · OpenAI 协议 (/chat/completions)</option>
                      <option value="responses">OpenAI · Responses (/responses)</option>
                      <option value="anthropic">兼容供应商 · Anthropic 协议 (/messages)</option>
                      <option value="auto">自动探测 (auto)</option>
                    </select></SettingsFieldHelp>
                    <ChevronDown className="pointer-events-none absolute right-10 top-1/2 h-4 w-4 -translate-y-1/2" style={{ color: 'var(--color-text-secondary)' }} />
                  </div>
                </FormField>

                <FormField label="API Key">
                  <div className="relative">
                    <SettingsFieldHelp helpId="ApiSettings:3"><input type={showKey ? 'text' : 'password'} className="themed-input w-full rounded-lg border py-2.5 pl-3 pr-11 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingProfile.api_key} onChange={(e) => updateProfile({ api_key: e.target.value })} placeholder="sk-..." autoComplete="off" /></SettingsFieldHelp>
                    <button type="button" onClick={() => setShowKey((v) => !v)} className="absolute right-10 top-1/2 -translate-y-1/2 rounded p-1.5" title={showKey ? '隐藏密钥' : '显示密钥'} style={{ color: 'var(--color-text-secondary)' }}>
                      {showKey ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                    </button>
                  </div>
                </FormField>

                {/* 模型类型 */}
                <FormField label="模型类型" action={
                  <span className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>不同模型支持不同能力</span>
                }>
                  <div className="flex flex-wrap gap-2">
                    {API_KINDS.map((k) => {
                      const selected = editingProfile.kind === k.value;
                      return (
                        <SettingsFieldHelp helpId="ApiSettings:kind" key={k.value} choice><button
                          key={k.value}
                          type="button"
                          onClick={() => updateProfile({ kind: k.value })}
                          className="flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-sm font-medium transition-fast"
                          style={{
                            backgroundColor: selected ? `color-mix(in srgb, ${k.tone} 12%, transparent)` : 'var(--color-bg-secondary)',
                            color: selected ? k.tone : 'var(--color-text-secondary)',
                            border: `1px solid ${selected ? k.tone : 'var(--color-border)'}`,
                          }}
                        >
                          {k.icon}
                          <span>{k.label}</span>
                        </button></SettingsFieldHelp>
                      );
                    })}
                  </div>
                </FormField>

                {/* 模型列表 */}
                <FormField label="模型列表" action={
                  <SettingsFieldHelp helpId="ApiSettings:action5" choice><button type="button" onClick={addModel} className="inline-flex items-center gap-1 text-xs" style={{ color: 'var(--color-accent)' }}>
                    <Plus className="h-3.5 w-3.5" /> 添加模型
                  </button></SettingsFieldHelp>
                }>
                  <div className="space-y-2">
                    {profileModels.map((model, index) => (
                      <div key={index} className="flex items-center gap-2 rounded-lg border p-3" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }}>
                        <Cpu className="h-4 w-4 shrink-0" style={{ color: 'var(--color-text-secondary)' }} />
                        <SettingsFieldHelp helpId="ApiSettings:4"><input className="min-w-0 flex-1 bg-transparent text-sm outline-none font-mono" style={{ color: 'var(--color-text-primary)' }} value={model} onChange={(e) => updateModelAt(index, e.target.value)} onBlur={() => void autofillModelSettings(model)} onKeyDown={(e) => { if (e.key === 'Enter') void autofillModelSettings(model); }} placeholder="模型名称，例如：gpt-4o-mini" /></SettingsFieldHelp>
                        <Hash className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--color-text-secondary)' }} />
                        <SettingsFieldHelp helpId="ApiSettings:action6" choice><button type="button" onClick={() => { const target = model.trim() || profileModels[index] || null; setModelEditor(target); if (target) void autofillModelSettings(target); }} className="rounded-md p-1.5 transition-colors hover:bg-white/10" style={{ color: 'var(--color-accent)' }} title="编辑模型设置" aria-label={`编辑 ${model || '模型'} 设置`}><Pencil className="h-3.5 w-3.5" /></button></SettingsFieldHelp>
                        <SettingsFieldHelp helpId="ApiSettings:action7" choice><button type="button" onClick={() => removeModelAt(index)} className="p-1" style={{ color: 'var(--color-danger)' }} title="删除模型"><Trash2 className="h-3.5 w-3.5" /></button></SettingsFieldHelp>
                      </div>
                    ))}
                  </div>
                </FormField>

                <div className={modelEditor ? 'fixed inset-0 z-[1000] flex items-center justify-center bg-black/65 p-4 backdrop-blur-sm' : 'hidden'} onClick={() => setModelEditor(null)}>
                <div className="max-h-[85vh] w-full max-w-3xl overflow-y-auto rounded-2xl border p-5 shadow-2xl" onClick={(event) => event.stopPropagation()} style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg)' }}>
                  <div className="mb-3 flex items-center justify-between gap-2">
                    <span className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>当前模型参数</span>
                    <span className="max-w-[220px] truncate font-mono text-xs" style={{ color: 'var(--color-accent)' }}>{editingModel || '请先填写模型名称'}</span>
                  </div>
                  <div className="grid gap-4 md:grid-cols-3">
                    <SmallField label="上下文窗口 Tokens"><SettingsFieldHelp helpId="ApiSettings:5"><input type="number" min={1} className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.context_window ?? ''} onChange={(e) => updateModelSettings({ context_window: e.target.value ? Math.max(1, Number(e.target.value)) : undefined })} placeholder="自动探测" /></SettingsFieldHelp></SmallField>
                    <SmallField label="最大输出 Tokens"><SettingsFieldHelp helpId="ApiSettings:6"><input type="number" min={1} className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.max_tokens ?? editingProfile?.max_tokens ?? ''} onChange={(e) => updateModelSettings({ max_tokens: e.target.value ? Math.max(1, Number(e.target.value)) : undefined })} /></SettingsFieldHelp></SmallField>
                    <SmallField label="Temperature"><SettingsFieldHelp helpId="ApiSettings:7"><input type="number" min={0} max={2} step="0.01" className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.temperature ?? ''} onChange={(e) => updateModelSettings({ temperature: e.target.value ? Math.max(0, Math.min(2, Number(e.target.value))) : undefined })} placeholder="默认" /></SettingsFieldHelp></SmallField>
                  </div>
                  <div className="mt-4 grid gap-3 md:grid-cols-2">
                    {(['image_input','audio_input'] as const).map(key => <SmallField key={key} label={key === 'image_input' ? '图片输入能力' : '音频输入能力'}><SettingsFieldHelp helpId="ApiSettings:8" detailId={`api.media.${key}`}><select className="themed-input w-full rounded-lg border px-3 py-2 text-sm" value={editingModelSettings[key] === undefined || editingModelSettings[key] === null ? 'auto' : String(editingModelSettings[key])} onChange={e=>updateModelSettings({[key]:e.target.value==='auto' ? undefined : e.target.value==='true'})}><option value="auto">自动</option><option value="true">支持原生输入</option><option value="false">不支持，使用兜底</option></select></SettingsFieldHelp></SmallField>)}
                    {(['vision','audio'] as const).map(kind => {const key=kind==='vision' ? 'vision_fallback_profile_id' : 'audio_fallback_profile_id';return <SmallField key={kind} label={kind==='vision' ? '读图兜底 API' : '转写兜底 API'}><SettingsFieldHelp helpId="ApiSettings:9" detailId={`api.media.${kind}`}><select className="themed-input w-full rounded-lg border px-3 py-2 text-sm" value={editingModelSettings[key] || ''} onChange={e=>updateModelSettings({[key]:e.target.value || undefined})}><option value="">自动使用该用途的首个配置</option>{profiles.filter(p=>p.kind===kind).map(p=><option key={p.id} value={p.id}>{p.name} · {p.model}</option>)}</select></SettingsFieldHelp></SmallField>})}
                  </div>
                  <p className="mt-2 text-xs" style={{color:'var(--color-text-secondary)'}}>原生音频仅用于支持音频的 OpenAI Chat 模型（WAV/MP3）；其他协议或格式使用语音转写。读图兜底会将视觉描述交给当前模型，原附件仍保存在会话中。生图请配置“图像生成”用途的 API，由 ImageGenerate 工具执行。</p>
                  <p className="mt-2 text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>参数按模型保存；切换模型后编辑的是对应模型，不会覆盖同一供应商的其他模型。</p>
                  <p className="mt-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{modelsDevLoading ? '正在查询 models.dev 模型信息…' : '输入模型名称并离开输入框后，将自动匹配上下文长度、最大输出和价格；无匹配时保留手动设置。'}</p>
                {/* 高级参数（折叠） */}
                <details className="rounded-lg border" style={{ borderColor: 'var(--color-border)' }}>
                  <summary className="cursor-pointer select-none px-4 py-3 text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>高级参数（生成、网络与计费）</summary>
                  <div className="space-y-4 border-t px-4 py-4" style={{ borderColor: 'var(--color-border)' }}>
                    <div className="grid gap-4 md:grid-cols-3">
                      <SmallField label="最大 Tokens"><SettingsFieldHelp helpId="ApiSettings:10"><input type="number" min={1} className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.max_tokens ?? ''} placeholder={String(editingProfile.max_tokens || 8192)} onChange={(e) => updateModelSettings({ max_tokens: e.target.value ? Math.max(1, Number(e.target.value)) : undefined })} /></SettingsFieldHelp></SmallField>
                      <SmallField label="Temperature"><SettingsFieldHelp helpId="ApiSettings:11"><input type="number" min={0} max={2} step="0.01" className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.temperature ?? ''} onChange={(e) => updateModelSettings({ temperature: e.target.value ? Math.max(0, Math.min(2, Number(e.target.value))) : undefined })} placeholder="默认" /></SettingsFieldHelp></SmallField>
                      <SmallField label="Top P"><SettingsFieldHelp helpId="ApiSettings:12"><input type="number" min={0} max={1} step="0.01" className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.top_p ?? ''} onChange={(e) => updateModelSettings({ top_p: e.target.value ? Math.max(0, Math.min(1, Number(e.target.value))) : undefined })} placeholder="默认" /></SettingsFieldHelp></SmallField>
                    </div>
                    <div className="grid gap-4 md:grid-cols-2">
                      <SmallField label="超时（毫秒）"><SettingsFieldHelp helpId="ApiSettings:13"><input type="number" min={1000} step={1000} className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingProfile.timeout_ms ?? ''} onChange={(e) => updateProfileOptionalNumber('timeout_ms', e.target.value)} placeholder="60000" /></SettingsFieldHelp></SmallField>
                      <SmallField label="代理地址"><SettingsFieldHelp helpId="ApiSettings:14"><input className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingProfile.proxy_url ?? ''} onChange={(e) => updateProfile({ proxy_url: e.target.value || undefined })} placeholder="http://127.0.0.1:7890" /></SettingsFieldHelp></SmallField>
                    </div>
                    <div className="grid gap-4 md:grid-cols-2">
                      <SmallField label="输入价格 / 百万 tokens"><SettingsFieldHelp helpId="ApiSettings:15"><input type="number" min={0} step="0.0001" className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.input_price_per_million ?? ''} onChange={(e) => updateModelSettings({ input_price_per_million: e.target.value ? Math.max(0, Number(e.target.value)) : undefined })} placeholder="可选" /></SettingsFieldHelp></SmallField>
                      <SmallField label="输出价格 / 百万 tokens"><SettingsFieldHelp helpId="ApiSettings:16"><input type="number" min={0} step="0.0001" className="themed-input w-full rounded-lg border px-3 py-2 text-sm" style={{ borderColor: 'var(--color-border)', background: 'var(--color-bg-input)' }} value={editingModelSettings.output_price_per_million ?? ''} onChange={(e) => updateModelSettings({ output_price_per_million: e.target.value ? Math.max(0, Number(e.target.value)) : undefined })} placeholder="可选" /></SettingsFieldHelp></SmallField>
                    </div>
                  </div>
                </details>
                <div className="mt-5 flex justify-end"><button type="button" className="themed-btn-secondary rounded-lg border px-4 py-2 text-sm" onClick={() => setModelEditor(null)}>完成</button></div>
                </div></div>

                {/* 底部操作 */}
                <div className="flex items-center justify-between gap-2 border-t pt-4" style={{ borderColor: 'var(--color-border)' }}>
                  <SettingsFieldHelp helpId="ApiSettings:action8" choice><button type="button" onClick={() => { if (!editingProfile.id) { addToast({ type: 'info', message: '请先保存供应商，再测试连接' }); return; } if (!editingProfile.enabled) { setEnableRequiredDialog(true); return; } void testProfile(editingProfile); }} disabled={testingProfile !== null || profileBusy || !editingProfile.id} aria-disabled={!editingProfile.enabled || !editingProfile.id} title={!editingProfile.id ? '请先保存供应商' : !editingProfile.enabled ? '启用供应商后才能测试连接' : undefined} className="themed-btn-secondary inline-flex items-center gap-1.5 rounded-lg border px-3 py-2 text-xs disabled:opacity-50" style={{ borderColor: 'var(--color-border)', opacity: editingProfile.enabled ? undefined : 0.55 }}>
                    <Wifi className="h-4 w-4" />{testingProfile === (editingProfile.id || 'editing') ? '测试中…' : '测试连接'}
                  </button></SettingsFieldHelp>
                </div>
              </div>
            </div>
          ) : (
            <div className="flex h-full flex-col items-center justify-center gap-2 p-8 text-center" style={{ color: 'var(--color-text-secondary)' }}>
              <Layers className="h-10 w-10 opacity-40" />
              <p className="text-sm">选择左侧的供应商进行配置，或点击“添加供应商”创建。</p>
            </div>
          )}
        </main>
      </div>

      {enableRequiredDialog && editingProfile && !editingProfile.enabled && (
        <div className="fixed inset-0 z-[1100] flex items-center justify-center bg-black/60 p-4" role="alertdialog" aria-modal="true" aria-labelledby="api-enable-required-title" aria-describedby="api-enable-required-description">
          <section className="w-full max-w-md rounded-2xl border p-6 shadow-2xl" style={{ background: 'var(--color-bg-primary)', color: 'var(--color-text-primary)', borderColor: 'var(--color-border)' }}>
            <h3 id="api-enable-required-title" className="text-base font-semibold">需要启用一个供应商</h3>
            <p id="api-enable-required-description" className="mt-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>导入或保存只会添加供应商配置。启用后才能在聊天框中选择它，也才能测试连接。</p>
            <div className="mt-5 flex justify-end gap-2">
              <button type="button" className="themed-btn-secondary rounded-lg border px-3 py-2 text-sm" onClick={() => setEnableRequiredDialog(false)}>稍后</button>
              <button type="button" disabled={!editingProfile.id || profileBusy} className="themed-btn-primary rounded-lg px-3 py-2 text-sm disabled:opacity-50" title={!editingProfile.id ? '请先保存供应商配置' : undefined} onClick={() => { if (editingProfile?.id) { setEnableRequiredDialog(false); void activateProfile(editingProfile); } }}>启用当前供应商</button>
            </div>
          </section>
        </div>
      )}
    </div>
  );
}

function FormField({ label, action, children }: { label: string; action?: ReactNode; children: ReactNode }) {
  return (
    <div>
      <div className="mb-2 flex items-center justify-between">
        <label className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{label}</label>
        {action}
      </div>
      {children}
    </div>
  );
}

function SmallField({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="block">
      <span className="mb-1.5 block text-xs font-medium" style={{ color: 'var(--color-text-secondary)' }}>{label}</span>
      {children}
    </label>
  );
}
