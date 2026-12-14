import { useEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Loader2, RotateCcw, Wrench } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useUIStore } from '../../stores/useUIStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { useConfigStore, type PermissionRule } from '../../stores/useConfigStore';
import { formatInvokeError } from '../../utils/errors';
import { mergePermissionToolRules } from '../../services/permissionRules';
import { FullscreenEditor } from './FullscreenEditor';
import { HelpTip } from './HelpTip';

export interface PermissionToolItem {
  name: string;
  category: string;
  behavior: string;
  default_behavior: string;
}

type T = (key: string, params?: Record<string, string | number>) => string;

const behaviorOptions = (t: T) => [
  { value: 'allow', label: t('permission.behavior.allow') },
  { value: 'ask', label: t('permission.behavior.ask') },
  { value: 'deny', label: t('permission.behavior.deny') },
  { value: 'hard_deny', label: t('permission.behavior.hardDeny') },
];

const behaviorColor = (behavior: string) => {
  switch (behavior) {
    case 'allow': return 'var(--color-success)';
    case 'ask': return 'var(--color-warning)';
    case 'deny':
    case 'hard_deny': return 'var(--color-danger)';
    default: return 'var(--color-text-secondary)';
  }
};

interface ProjectRule extends PermissionRule { source: string }

/** 项目/托管层的规则：只读，提示这些规则会与个人默认叠加（项目里的拒绝规则始终优先）。 */
function ProjectRulesNotice() {
  const { t } = useI18n();
  const sessionId = useSessionStore(state => state.currentSession?.id);
  const [rules, setRules] = useState<ProjectRule[]>([]);
  useEffect(() => {
    let alive = true;
    invoke<ProjectRule[]>('list_project_permission_rules', { sessionId })
      .then(list => { if (alive) setRules(list.filter(rule => !rule.command_pattern?.trim())); })
      .catch(() => { if (alive) setRules([]); });
    return () => { alive = false; };
  }, [sessionId]);
  if (rules.length === 0) return null;
  const label = (behavior: string) => ({ allow: t('permission.behavior.allow'), ask: t('permission.behavior.ask'), deny: t('permission.behavior.deny') } as Record<string, string>)[behavior] || behavior;
  return (
    <details className="rounded-lg border px-3 py-2 text-xs" style={{ borderColor: 'var(--color-border)' }}>
      <summary className="cursor-pointer select-none">{t('permission.editor.projectRules', { count: rules.length })}</summary>
      <ul className="mt-2 space-y-1">
        {rules.map((rule, index) => (
          <li key={`${rule.source}-${index}`} className="flex items-baseline gap-2">
            <span className="shrink-0 font-medium" style={{ color: behaviorColor(rule.behavior) }}>{label(rule.behavior)}</span>
            <code className="min-w-0 break-all">{rule.tool_name}{rule.command_pattern ? `(${rule.command_pattern})` : ''}</code>
            <span className="ml-auto min-w-0 break-all opacity-60" title={rule.source}>{rule.source}</span>
          </li>
        ))}
      </ul>
    </details>
  );
}


const afterSave = async () => {
  // 规则改动影响运行时配置：刷新全局 config store，让其它界面跟上。
  await useConfigStore.getState().loadConfig();
  window.dispatchEvent(new CustomEvent('permission-presets-updated'));
};

// ---------------------------------------------------------------------------
// 终端命令规则
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 工具权限：只在编辑预设时显示（弹窗），页面上默认不出现
// ---------------------------------------------------------------------------

/** 预设详情页里的入口：工具权限只在这里出现，页面上默认不显示。 */
export function ToolPermissionsEntry({ disabled }: { disabled?: boolean }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  return (
    <div className="flex items-center justify-between gap-3 rounded-lg border px-3 py-2" style={{ borderColor: 'var(--color-border)' }}>
      <div className="flex min-w-0 items-center gap-2 text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>
        <Wrench className="h-4 w-4 shrink-0" />
        <span className="truncate">{t('permission.toolPermissions')}</span>
        <HelpTip>{t('permission.editor.toolsHint')}</HelpTip>
      </div>
      <button type="button" disabled={disabled} onClick={() => setOpen(true)}
        className="themed-btn-secondary shrink-0 rounded-lg px-3 py-1.5 text-sm disabled:opacity-50">
        {t('permission.editor.edit')}
      </button>
      {open && <ToolPermissionsEditor onClose={() => setOpen(false)} />}
    </div>
  );
}

function ToolPermissionsEditor({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const addToast = useUIStore(state => state.addToast);
  const sessionId = useSessionStore(state => state.currentSession?.id);
  const [tools, setTools] = useState<PermissionToolItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [version, setVersion] = useState(0);
  const base = useRef<PermissionRule[]>([]);
  const edited = useRef(new Set<string>());
  const reset = useRef(new Set<string>());
  const dirty = version > 0;

  const load = async () => {
    setLoading(true);
    try {
      const [items, rules] = await Promise.all([
        invoke<PermissionToolItem[]>('list_available_permission_tools', { sessionId }),
        invoke<PermissionRule[]>('list_global_permission_rules'),
      ]);
      base.current = rules.filter(rule => !rule.command_pattern?.trim());
      edited.current.clear();
      reset.current.clear();
      setTools(items || []);
      setVersion(0);
    } catch (error) {
      addToast({ type: 'error', message: t('gui.permissionsLoadFailed', { error: formatInvokeError(error) }) });
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => { void load(); }, []);

  const groups = useMemo(() => {
    const map = new Map<string, PermissionToolItem[]>();
    for (const tool of tools) map.set(tool.category, [...(map.get(tool.category) || []), tool]);
    return Array.from(map.entries());
  }, [tools]);

  const setBehavior = (name: string, behavior: string) => {
    reset.current.delete(name);
    edited.current.add(name);
    setTools(current => current.map(tool => (tool.name === name ? { ...tool, behavior } : tool)));
    setVersion(value => value + 1);
  };
  const resetTool = (name: string) => {
    reset.current.add(name);
    edited.current.add(name);
    setTools(current => current.map(tool => (tool.name === name ? { ...tool, behavior: tool.default_behavior } : tool)));
    setVersion(value => value + 1);
  };

  const save = async () => {
    setBusy(true);
    try {
      const rules = mergePermissionToolRules(base.current, tools, edited.current, reset.current);
      await invoke('save_global_permission_rules', { kind: 'tool', rules });
      await load();
      await afterSave();
      addToast({ type: 'success', message: t('gui.permissionsSaved') });
    } catch (error) {
      addToast({ type: 'error', message: t('gui.saveFailed', { error: formatInvokeError(error) }) });
    } finally {
      setBusy(false);
    }
  };

  const label = (behavior: string) => behaviorOptions(t).find(option => option.value === behavior)?.label || behavior;

  return (
    <FullscreenEditor
      title={<span className="inline-flex items-center gap-2"><Wrench className="h-5 w-5" />{t('permission.toolPermissions')}<HelpTip>{t('permission.editor.savedGlobally')}</HelpTip></span>}
      dirty={dirty} busy={busy || loading} onSave={save} onClose={onClose}
    >
      <ProjectRulesNotice />
      {loading ? (
        <div className="flex items-center gap-2 py-8 text-sm"><Loader2 className="h-4 w-4 animate-spin" />{t('permission.loadingToolPermissions')}</div>
      ) : tools.length === 0 ? (
        <div className="rounded-lg p-3 text-sm themed-card" style={{ color: 'var(--color-text-secondary)' }}>{t('permission.toolRegistryEmpty')}</div>
      ) : (
        <div className="space-y-4">
          {groups.map(([category, items]) => (
            <section key={category} className="space-y-2">
              <div className="flex items-center gap-2 text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>
                {category}<span className="text-xs opacity-70">{items.length}</span>
              </div>
              {items.map(tool => (
                <div key={tool.name} className="grid grid-cols-[minmax(0,1fr)_170px_36px] items-center gap-3 rounded-lg p-3 themed-card">
                  <div className="min-w-0">
                    <div className="truncate text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{tool.name}</div>
                    <div className="mt-0.5 text-xs" style={{ color: behaviorColor(tool.default_behavior) }}>
                      {t('permission.defaultPrefix')} {label(tool.default_behavior)}
                    </div>
                  </div>
                  <select value={tool.behavior} disabled={busy} onChange={event => setBehavior(tool.name, event.target.value)}
                    className="rounded-lg px-3 py-2 text-sm outline-none themed-input" style={{ color: behaviorColor(tool.behavior) }}>
                    {behaviorOptions(t).filter(option => option.value !== 'hard_deny').map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
                  </select>
                  <button type="button" title={t('permission.resetToDefault')} aria-label={t('permission.resetToolPermission', { tool: tool.name })}
                    onClick={() => resetTool(tool.name)} disabled={busy || tool.behavior === tool.default_behavior}
                    className="rounded-lg p-2 disabled:opacity-30 themed-btn-secondary"><RotateCcw className="h-4 w-4" /></button>
                </div>
              ))}
            </section>
          ))}
        </div>
      )}
    </FullscreenEditor>
  );
}
