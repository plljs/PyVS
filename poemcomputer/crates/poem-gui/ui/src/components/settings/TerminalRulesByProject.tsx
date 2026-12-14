import { useEffect, useMemo, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { ChevronRight, FolderOpen, FolderPlus, FolderX, Loader2, Plus, ShieldAlert, ShieldCheck, Terminal, Trash2 } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useUIStore } from '../../stores/useUIStore';
import type { PermissionRule } from '../../stores/useConfigStore';
import { formatInvokeError } from '../../utils/errors';
import { FullscreenEditor } from './FullscreenEditor';
import { HelpTip } from './HelpTip';

interface ProjectEntry {
  path: string;
  exists: boolean;
  rule_count: number;
  current: boolean;
  trusted: boolean;
  trust_direct?: boolean;
  trust_inherited_from?: string | null;
}

type T = (key: string, params?: Record<string, string | number>) => string;

const terminalOptions = ['PowerShell', 'Bash', 'Shell', 'cmd'];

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

const uiBehavior = (rule: PermissionRule) => (rule.hard_deny ? 'hard_deny' : rule.behavior || 'ask');

const normalizeForSave = (rule: PermissionRule): PermissionRule => {
  const behavior = uiBehavior(rule);
  return {
    ...rule,
    tool_name: rule.tool_name.trim(),
    behavior: behavior === 'hard_deny' ? 'deny' : behavior,
    command_pattern: rule.command_pattern?.trim() || undefined,
    terminal: rule.terminal?.trim() || undefined,
    hard_deny: behavior === 'hard_deny',
  };
};

const emptyRule = (): PermissionRule => ({
  id: crypto.randomUUID(), tool_name: 'PowerShell', behavior: 'ask', command_pattern: '', terminal: 'PowerShell', hard_deny: false,
});

const sample = (id: string, terminal: string, pattern: string, behavior: string, hard = false): PermissionRule =>
  ({ id, tool_name: terminal, behavior, command_pattern: pattern, terminal, hard_deny: hard });

const sampleRules: PermissionRule[] = [
  sample('terminal-powershell-read', 'PowerShell', 'Get-ChildItem:*', 'allow'),
  sample('terminal-powershell-output', 'PowerShell', 'Write-Output:*', 'allow'),
  sample('terminal-powershell-remove', 'PowerShell', 'Remove-Item:*', 'deny', true),
  sample('terminal-cmd-dir', 'cmd', 'dir:*', 'allow'),
  sample('terminal-cmd-del', 'cmd', 'del:*', 'deny', true),
  sample('terminal-bash-npm-run', 'Bash', 'npm run:*', 'ask'),
  sample('terminal-bash-rm', 'Bash', 'rm:*', 'deny', true),
];

const sameRules = (a: PermissionRule[], b: PermissionRule[]) => JSON.stringify(a) === JSON.stringify(b);

/** 路径显示：末级目录名突出，完整路径放在下方和 title 里。 */
const folderName = (path: string) => {
  const parts = path.replace(/[\\/]+$/, '').split(/[\\/]/);
  return parts[parts.length - 1] || path;
};

/**
 * 终端命令规则：独立于预设，按项目路径分组。页面上只显示项目路径列表（每项带规则数量），
 * 点进某个项目才看到并编辑它自己的规则；不同项目的规则互不影响。
 */
export function TerminalRulesByProject() {
  const { t } = useI18n();
  const addToast = useUIStore(state => state.addToast);
  const [projects, setProjects] = useState<ProjectEntry[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [newPath, setNewPath] = useState('');
  const [extra, setExtra] = useState<string[]>([]);

  const load = async () => {
    try {
      const listed = await invoke<ProjectEntry[]>('list_terminal_rule_projects');
      const known = new Set(listed.map(item => item.path.replace(/[\\/]+$/, '').toLowerCase()));
      const added: ProjectEntry[] = [];
      for (const path of extra) {
        if (known.has(path.replace(/[\\/]+$/, '').toLowerCase())) continue;
        try {
          const resolved = await invoke<string>('validate_project_path', { path });
          const rules = await invoke<unknown[]>('list_project_terminal_rules', { project: resolved });
          added.push({ path: resolved, exists: true, rule_count: rules.length, current: false, trusted: false, trust_direct: false, trust_inherited_from: null });
        } catch { /* 手动添加的路径后来不存在了：不显示 */ }
      }
      setProjects([...listed, ...added]);
    } catch (error) {
      setProjects([]);
      addToast({ type: 'error', message: t('gui.permissionsLoadFailed', { error: formatInvokeError(error) }) });
    }
  };

  useEffect(() => {
    let alive = true;
    (async () => {
      // 旧版本把终端规则存在个人默认里；先搬到当前项目再显示列表。失败不影响显示（规则仍留在原处生效）。
      try {
        const report = await invoke<{ found: number; moved: number; target: string | null }>('migrate_legacy_terminal_rules_to_current_project');
        if (alive && report.moved > 0) {
          addToast({ type: 'info', message: t('permission.editor.migrated', { count: report.moved, path: report.target || '' }) });
        }
      } catch (error) {
        if (alive) addToast({ type: 'warning', message: t('permission.editor.migrateFailed', { error: formatInvokeError(error) }) });
      }
      if (alive) await load();
    })();
    return () => { alive = false; };
  }, []);

  const addProject = async () => {
    const value = newPath.trim();
    if (!value) return;
    try {
      const resolved = await invoke<string>('validate_project_path', { path: value });
      setExtra(current => (current.includes(resolved) ? current : [...current, resolved]));
      setNewPath('');
      setAdding(false);
      setSelected(resolved);
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    }
  };

  useEffect(() => { if (extra.length) void load(); }, [extra]);

  const [trustBusy, setTrustBusy] = useState<string | null>(null);

  /** 只改这一个项目的信任状态；成功后重新读取列表，其它项目的显示以后端为准。 */
  const changeTrust = async (path: string, trust: boolean) => {
    const confirmed = window.confirm(t(trust ? 'permission.editor.trustConfirm' : 'permission.editor.untrustConfirm', { path }));
    if (!confirmed) return;
    setTrustBusy(path);
    try {
      await invoke(trust ? 'trust_project' : 'untrust_project', { project: path });
      addToast({ type: 'success', message: t(trust ? 'permission.editor.trusted' : 'permission.editor.untrusted') });
      await load();
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally {
      setTrustBusy(null);
    }
  };

  return (
    <section className="space-y-2 rounded-lg border p-3" style={{ borderColor: 'var(--color-border)' }}>
      <h4 className="flex items-center gap-2 font-medium">
        <Terminal className="h-4 w-4" />
        {t('permission.terminalRules')}
        <HelpTip>
          <p>{t('permission.explicitAlwaysAllow')}</p>
          <p className="mt-2">{t('permission.editor.terminalByProjectHint')}</p>
          <p className="mt-2">{t('permission.editor.trustHint')}</p>
        </HelpTip>
        <button type="button" onClick={() => setAdding(value => !value)} title={t('permission.editor.addProject')}
          aria-label={t('permission.editor.addProject')} className="ml-auto inline-flex h-8 w-8 items-center justify-center rounded-lg hover:bg-black/5 dark:hover:bg-white/5">
          <FolderPlus className="h-4 w-4" />
        </button>
      </h4>
      {adding && (
        <div className="flex items-center gap-2">
          <input autoFocus value={newPath} onChange={event => setNewPath(event.target.value)}
            onKeyDown={event => {
              if (event.key === 'Enter') { event.preventDefault(); void addProject(); }
              if (event.key === 'Escape') { event.stopPropagation(); setAdding(false); }
            }}
            placeholder={t('permission.editor.addProjectPlaceholder')} aria-label={t('permission.editor.addProject')}
            className="min-w-0 flex-1 rounded-lg px-3 py-2 text-sm outline-none themed-input" />
          <button type="button" disabled={!newPath.trim()} onClick={() => void addProject()}
            className="themed-btn-secondary shrink-0 rounded-lg px-3 py-2 text-sm disabled:opacity-50">{t('permission.editor.add')}</button>
        </div>
      )}
      {projects === null ? (
        <div className="flex items-center gap-2 py-3 text-sm opacity-75"><Loader2 className="h-4 w-4 animate-spin" />{t('permission.loadingToolPermissions')}</div>
      ) : projects.length === 0 ? (
        <div className="py-2 text-sm opacity-75">{t('permission.editor.noProjects')}</div>
      ) : (
        <ul className="space-y-1">
          {projects.map(project => (
            <li key={project.path} className="space-y-1">
              <button type="button" disabled={!project.exists} onClick={() => setSelected(project.path)}
                title={project.exists ? project.path : `${project.path}\n${t('permission.editor.projectMissingHint')}`}
                className="flex w-full items-center gap-3 rounded-lg border px-3 py-2 text-left disabled:cursor-not-allowed disabled:opacity-60 hover:bg-black/5 dark:hover:bg-white/5"
                style={{ borderColor: project.current ? 'var(--color-accent)' : 'var(--color-border)' }}>
                {project.exists ? <FolderOpen className="h-4 w-4 shrink-0" /> : <FolderX className="h-4 w-4 shrink-0" />}
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-2 text-sm font-medium">
                    <span className="truncate">{folderName(project.path)}</span>
                    {project.current && <span className="shrink-0 rounded px-1 text-[10px] opacity-80" style={{ border: '1px solid var(--color-border)' }}>{t('permission.editor.currentProject')}</span>}
                  </span>
                  <span className="block truncate text-xs opacity-65">{project.path}</span>
                </span>
                <span className="shrink-0 text-xs opacity-70">{project.exists ? t('permission.editor.ruleCount', { count: project.rule_count }) : t('permission.editor.projectMissing')}</span>
                <ChevronRight className="h-4 w-4 shrink-0 opacity-50" />
              </button>
              {project.exists && (
                <div className="flex items-center gap-2 px-3 text-xs" style={{ color: project.trusted ? 'var(--color-success)' : 'var(--color-warning)' }}>
                  {project.trusted ? <ShieldCheck className="h-3.5 w-3.5 shrink-0" /> : <ShieldAlert className="h-3.5 w-3.5 shrink-0" />}
                  <span className="min-w-0 flex-1" data-testid="trust-status">
                    {project.trusted
                      ? (project.trust_direct ? t('permission.editor.trustedDirect') : t('permission.editor.trustedInherited', { path: project.trust_inherited_from || '' }))
                      : (project.rule_count > 0 ? t('permission.editor.untrustedNote') : t('permission.editor.untrustedShort'))}
                  </span>
                  {project.trusted ? (
                    <button type="button" disabled={trustBusy === project.path} onClick={() => void changeTrust(project.path, false)}
                      aria-label={`${t('permission.editor.untrustProject')} ${project.path}`} className="shrink-0 underline disabled:opacity-50">{t('permission.editor.untrustProject')}</button>
                  ) : (
                    <button type="button" disabled={trustBusy === project.path} onClick={() => void changeTrust(project.path, true)}
                      aria-label={`${t('permission.editor.trustProject')} ${project.path}`} className="shrink-0 underline disabled:opacity-50">{t('permission.editor.trustProject')}</button>
                  )}
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
      {selected && <ProjectRulesEditor project={selected} onClose={() => { setSelected(null); void load(); }} />}
    </section>
  );
}

function ProjectRulesEditor({ project, onClose }: { project: string; onClose: () => void }) {
  const { t } = useI18n();
  const addToast = useUIStore(state => state.addToast);
  const [saved, setSaved] = useState<PermissionRule[]>([]);
  const [rules, setRules] = useState<PermissionRule[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const dirty = useMemo(() => !sameRules(saved, rules), [saved, rules]);
  const invalid = rules.some(rule => !rule.tool_name.trim() || !rule.command_pattern?.trim());

  const load = async () => {
    setLoading(true);
    try {
      const list = await invoke<PermissionRule[]>('list_project_terminal_rules', { project });
      setSaved(list);
      setRules(list);
    } catch (error) {
      addToast({ type: 'error', message: t('gui.permissionsLoadFailed', { error: formatInvokeError(error) }) });
    } finally {
      setLoading(false);
    }
  };
  useEffect(() => { void load(); }, [project]);

  const update = (id: string, updates: Partial<PermissionRule>) =>
    setRules(current => current.map(rule => {
      if (rule.id !== id) return rule;
      const next = { ...rule, ...updates };
      if (updates.terminal) next.tool_name = updates.terminal;
      if (updates.behavior === 'hard_deny') next.hard_deny = true;
      else if (updates.behavior) next.hard_deny = false;
      return next;
    }));

  const addSamples = () => setRules(current => {
    const key = (rule: PermissionRule) => `${rule.tool_name}|${rule.command_pattern}|${rule.hard_deny}`;
    const existing = new Set(current.map(key));
    return [...current, ...sampleRules.filter(rule => !existing.has(key(rule))).map(rule => ({ ...rule, id: `${rule.id}-${crypto.randomUUID()}` }))];
  });

  const save = async () => {
    if (invalid) { addToast({ type: 'error', message: t('settings.persistence.ruleIncomplete') }); return; }
    setBusy(true);
    try {
      await invoke('save_project_terminal_rules', { project, rules: rules.map(normalizeForSave) });
      await load();
      addToast({ type: 'success', message: t('gui.permissionsSaved') });
    } catch (error) {
      addToast({ type: 'error', message: t('gui.saveFailed', { error: formatInvokeError(error) }) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <FullscreenEditor
      title={<span className="inline-flex min-w-0 items-center gap-2"><Terminal className="h-5 w-5 shrink-0" /><span className="truncate">{folderName(project)}</span><HelpTip>{t('permission.commandPatternHelp')}</HelpTip></span>}
      subtitle={<span className="break-all">{project}</span>}
      dirty={dirty} busy={busy || loading} saveDisabled={invalid}
      onSave={save} onClose={onClose}
      actions={<>
        <button type="button" disabled={busy} onClick={addSamples} className="themed-btn-secondary rounded-lg px-3 py-2 text-sm disabled:opacity-50">{t('permission.addSamples')}</button>
        <button type="button" disabled={busy} onClick={() => setRules(current => [...current, emptyRule()])}
          className="themed-btn-secondary inline-flex items-center gap-2 rounded-lg px-3 py-2 text-sm disabled:opacity-50"><Plus className="h-4 w-4" />{t('permission.addCommand')}</button>
      </>}
    >
      {loading ? (
        <div className="flex items-center gap-2 py-8 text-sm"><Loader2 className="h-4 w-4 animate-spin" />{t('permission.loadingToolPermissions')}</div>
      ) : rules.length === 0 ? (
        <div className="rounded-lg p-3 text-sm themed-card" style={{ color: 'var(--color-text-secondary)' }}>{t('permission.noCustomTerminalRules')}</div>
      ) : (
        <div className="space-y-2">
          {rules.map(rule => {
            const behavior = uiBehavior(rule);
            return (
              <div key={rule.id} className="grid grid-cols-[130px_minmax(0,1fr)_140px_36px] items-center gap-3 rounded-lg p-3 themed-card">
                <select value={rule.terminal || rule.tool_name || 'PowerShell'} disabled={busy}
                  onChange={event => update(rule.id, { terminal: event.target.value, tool_name: event.target.value })}
                  className="rounded-lg px-3 py-2 text-sm outline-none themed-input">
                  {terminalOptions.map(option => <option key={option} value={option}>{option}</option>)}
                </select>
                <input value={rule.command_pattern || ''} disabled={busy}
                  onChange={event => update(rule.id, { command_pattern: event.target.value })}
                  placeholder={t('permission.commandPatternPlaceholder')}
                  className="min-w-0 rounded-lg px-3 py-2 text-sm outline-none themed-input" />
                <select value={behavior} disabled={busy} onChange={event => update(rule.id, { behavior: event.target.value })}
                  className="rounded-lg px-3 py-2 text-sm outline-none themed-input" style={{ color: behaviorColor(behavior) }}>
                  {behaviorOptions(t).map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
                </select>
                <button type="button" disabled={busy} title={t('permission.deleteCommandRule')} aria-label={t('permission.deleteCommandRule')}
                  onClick={() => setRules(current => current.filter(item => item.id !== rule.id))}
                  className="rounded-lg p-2 themed-btn-secondary"><Trash2 className="h-4 w-4" /></button>
              </div>
            );
          })}
        </div>
      )}
    </FullscreenEditor>
  );
}
