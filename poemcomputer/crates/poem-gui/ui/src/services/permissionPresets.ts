import { invoke } from '@tauri-apps/api/core';
import { translateCurrent } from "../i18n";
import { useConfigStore } from '../stores/useConfigStore';

/** 三个内置档位。真正的权限行为只由它们决定，自定义预设只是它们的别名。 */
export const BUILTIN_LEVELS = ['ask_external', 'risk_only', 'full_access'] as const;
export type BuiltinLevel = typeof BUILTIN_LEVELS[number];

export interface PermissionPresetDefinition {
  id: string;
  /** 为空表示使用内置默认译名（仅内置预设可为空）。 */
  name: string;
  description: string;
  level: BuiltinLevel;
  builtin: boolean;
}

/** 预设 id 的类型：内置档位名或用户自定义 id。 */
export type PermissionPreset = string;

export const isBuiltinLevel = (value: string): value is BuiltinLevel =>
  (BUILTIN_LEVELS as readonly string[]).includes(value);

const defaultName = (level: BuiltinLevel) => translateCurrent(`permission.preset.${level}`);
const defaultDescription = (level: BuiltinLevel) => translateCurrent(`permission.preset.${level}.description`);

/** 用于显示的名称与描述：内置预设没有自定义内容时回退到默认译名。 */
export function presetDisplay(preset: PermissionPresetDefinition): { name: string; description: string } {
  const builtin = isBuiltinLevel(preset.id) && preset.builtin;
  return {
    name: preset.name.trim() || (builtin ? defaultName(preset.id as BuiltinLevel) : preset.id),
    description: preset.description.trim() || (builtin ? defaultDescription(preset.id as BuiltinLevel) : ''),
  };
}

/** 后端读取失败时的兜底：只有内置三项，保证界面永远能选档位。 */
export function fallbackPresets(): PermissionPresetDefinition[] {
  return BUILTIN_LEVELS.map(level => ({ id: level, name: '', description: '', level, builtin: true }));
}

export async function listPermissionPresets(): Promise<PermissionPresetDefinition[]> {
  try {
    const presets = await invoke<PermissionPresetDefinition[]>('list_permission_presets');
    return Array.isArray(presets) && presets.length > 0 ? presets : fallbackPresets();
  } catch {
    return fallbackPresets();
  }
}

export async function savePermissionPresets(presets: PermissionPresetDefinition[]): Promise<PermissionPresetDefinition[]> {
  return invoke<PermissionPresetDefinition[]>('save_permission_presets', { presets });
}

export async function applyPermissionPreset(preset: PermissionPreset, sessionId?: string, workingDirectory?: string) {
  // 是否存在由后端校验（未知 id 会被拒绝）；这里只挡住明显的空值。
  if (!preset || !preset.trim()) throw new Error(translateCurrent("ui.text.f83ec1272b18"));
  await useConfigStore.getState().savePermissionPreset(preset, sessionId, workingDirectory);
}

/** 聊天框切换：只对当前会话生效（内存中，重启后回落到设置页的全局默认）。 */
export async function applySessionPermissionPreset(preset: PermissionPreset, sessionId: string) {
  if (!preset || !preset.trim()) throw new Error(translateCurrent("ui.text.f83ec1272b18"));
  await invoke<void>('set_session_permission_preset', { sessionId, preset });
}

export interface PresetImportSummary { added: number; updated: number; skipped: number; elevated: number }

/** 导出全部预设为 JSON 文本（只含预设定义）。 */
export async function exportPermissionPresets(): Promise<string> {
  return invoke<string>('export_permission_presets');
}

/** 导入预设：永远是新增或只改内置预设的名称/描述，不会覆盖或放宽现有预设的级别。 */
export async function importPermissionPresets(content: string): Promise<{ presets: PermissionPresetDefinition[]; summary: PresetImportSummary }> {
  return invoke('import_permission_presets', { content });
}

/** 触发浏览器下载一个 JSON 文件。 */
export function downloadJson(filename: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: 'application/json' }));
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** 恢复为全局默认：清除当前会话的临时覆盖。 */
export async function clearSessionPermissionPreset(sessionId: string) {
  await invoke<void>('set_session_permission_preset', { sessionId, preset: null });
}

export interface SessionPermissionState {
  preset: string | null;
  /** session = 仅本会话的临时覆盖；global = 设置页的全局默认。 */
  scope: 'session' | 'global';
  globalPreset: string | null;
}

export async function getSessionPermissionState(sessionId?: string): Promise<SessionPermissionState | null> {
  try {
    return await invoke<SessionPermissionState>('get_session_permission_state', { sessionId });
  } catch {
    return null;
  }
}

/** 新建自定义预设时使用的 id（后端只接受字母、数字、下划线和连字符）。 */
export function newPresetId(existing: PermissionPresetDefinition[]): string {
  const taken = new Set(existing.map(item => item.id));
  for (let index = 1; index < 1000; index++) {
    const candidate = `custom-${index}`;
    if (!taken.has(candidate)) return candidate;
  }
  return `custom-${crypto.randomUUID().slice(0, 8)}`;
}

/** 级别从宽到严的排序，用于界面提示“比 X 更宽”。 */
export const levelRisk: Record<BuiltinLevel, number> = { ask_external: 1, risk_only: 2, full_access: 3 };
