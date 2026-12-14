import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Copy, Download, Loader2, Pencil, PencilLine, Plus, Trash2, Upload } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError } from '../../utils/errors';
import {
  BUILTIN_LEVELS, downloadJson, exportPermissionPresets, fallbackPresets, importPermissionPresets,
  listPermissionPresets, newPresetId, presetDisplay, savePermissionPresets,
  type BuiltinLevel, type PermissionPresetDefinition,
} from '../../services/permissionPresets';
import { FullscreenEditor } from './FullscreenEditor';
import { HelpTip } from './HelpTip';
import { ToolPermissionsEntry } from './PermissionRuleEditors';

interface Props {
  /** 当前生效的预设 id（用于高亮与“使用”）。 */
  activePreset: string | null;
  /** 应用某个预设（写入对应的内置档位，保存为个人默认）。 */
  onApply: (id: string) => Promise<void> | void;
  /** 预设定义保存成功后通知父级重新读取。 */
  onSaved: () => void;
  disabled?: boolean;
}

const MAX_NAME = 40;
const MAX_DESCRIPTION = 200;

const iconButton = 'inline-flex h-8 w-8 items-center justify-center rounded-lg disabled:opacity-40 hover:bg-black/5 dark:hover:bg-white/5';

/**
 * 预设以卡片呈现：卡片上只有名称和 编辑 / 重命名 / 复制 / 删除。
 * 每次操作（重命名、复制、删除、改级别/描述）都直接保存到个人默认（全局），不依赖工作区；
 * 保存失败会回滚显示，不会出现界面与磁盘不一致。
 */
export function PermissionPresetManager({ activePreset, onApply, onSaved, disabled = false }: Props) {
  const { t } = useI18n();
  const addToast = useUIStore(state => state.addToast);
  const [presets, setPresets] = useState<PermissionPresetDefinition[]>(fallbackPresets);
  const [busy, setBusy] = useState(false);
  const [renaming, setRenaming] = useState<{ id: string; value: string } | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);

  const reload = async () => setPresets(await listPermissionPresets());
  useEffect(() => { void reload(); }, []);

  /** 保存整组定义；成功才更新界面，失败提示并保持原样。 */
  const persist = async (next: PermissionPresetDefinition[], notify = true): Promise<boolean> => {
    setBusy(true);
    try {
      const result = await savePermissionPresets(next);
      setPresets(result);
      if (notify) addToast({ type: 'success', message: t('permission.presetManager.saved') });
      onSaved();
      return true;
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
      return false;
    } finally {
      setBusy(false);
    }
  };

  const duplicate = async (source: PermissionPresetDefinition) => {
    const display = presetDisplay(source);
    const copy: PermissionPresetDefinition = {
      id: newPresetId(presets),
      name: `${display.name} ${t('permission.editor.copySuffix')}`.slice(0, MAX_NAME),
      description: display.description.slice(0, MAX_DESCRIPTION),
      level: source.level as BuiltinLevel,
      builtin: false,
    };
    await persist([...presets, copy]);
  };

  const remove = async (item: PermissionPresetDefinition) => {
    if (item.builtin) return;
    if (!window.confirm(t('permission.editor.deleteConfirm', { name: presetDisplay(item).name }))) return;
    if (editingId === item.id) setEditingId(null);
    await persist(presets.filter(entry => entry.id !== item.id));
  };

  const addPreset = async () => {
    const created: PermissionPresetDefinition = {
      id: newPresetId(presets), name: t('permission.editor.newPresetName'), description: '', level: 'ask_external', builtin: false,
    };
    if (await persist([...presets, created], false)) {
      // 新建后直接进入重命名，让用户马上给它取名。
      setRenaming({ id: created.id, value: created.name });
    }
  };

  const commitRename = async () => {
    if (!renaming) return;
    const target = presets.find(item => item.id === renaming.id);
    const value = renaming.value.trim();
    setRenaming(null);
    if (!target || value === target.name) return;
    // 自定义预设不能没有名字；内置预设留空表示恢复默认译名。
    if (!value && !target.builtin) { addToast({ type: 'error', message: t('permission.presetManager.nameRequired') }); return; }
    await persist(presets.map(item => (item.id === target.id ? { ...item, name: value } : item)));
  };

  const exportAll = async () => {
    try { downloadJson('poem-permission-presets.json', await exportPermissionPresets()); }
    catch (error) { addToast({ type: 'error', message: formatInvokeError(error) }); }
  };

  const importFile = async (file: File) => {
    if (file.size > 256 * 1024) { addToast({ type: 'error', message: t('permission.editor.importTooLarge') }); return; }
    setBusy(true);
    try {
      const { presets: merged, summary } = await importPermissionPresets(await file.text());
      setPresets(merged);
      addToast({ type: 'success', message: t('permission.editor.importDone', { added: summary.added, updated: summary.updated, skipped: summary.skipped }) });
      if (summary.elevated > 0) addToast({ type: 'warning', message: t('permission.editor.importElevated', { count: summary.elevated }) });
      onSaved();
    } catch (error) {
      addToast({ type: 'error', message: formatInvokeError(error) });
    } finally {
      setBusy(false);
    }
  };

  const locked = disabled || busy;
  const editing = useMemo(() => presets.find(item => item.id === editingId) || null, [presets, editingId]);

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1 text-xs opacity-80">
          {t('permission.editor.savedGlobally')}
          <HelpTip>
            <p>{t('permission.presetManager.levelNote')}</p>
            <p className="mt-2">{t('permission.presetsLive')}</p>
            <p className="mt-2">{t('permission.rulesPreserved')}</p>
          </HelpTip>
        </span>
        <div className="flex items-center gap-1">
          <input ref={fileInput} type="file" accept=".json,application/json" className="hidden" aria-label={t('permission.editor.import')}
            onChange={event => { const file = event.target.files?.[0]; event.target.value = ''; if (file) void importFile(file); }} />
          <button type="button" disabled={locked} onClick={() => fileInput.current?.click()} title={t('permission.editor.import')}
            aria-label={t('permission.editor.import')} className={iconButton}><Upload className="h-4 w-4" /></button>
          <button type="button" disabled={locked} onClick={() => void exportAll()} title={t('permission.editor.export')}
            aria-label={t('permission.editor.export')} className={iconButton}><Download className="h-4 w-4" /></button>
          <button type="button" disabled={locked} onClick={() => void addPreset()} title={t('permission.presetManager.add')}
            aria-label={t('permission.presetManager.add')} className={iconButton}><Plus className="h-4 w-4" /></button>
        </div>
      </div>

      <div className="grid gap-2 sm:grid-cols-2">
        {presets.map(item => {
          const display = presetDisplay(item);
          const active = activePreset === item.id;
          const isRenaming = renaming?.id === item.id;
          return (
            <div key={item.id} className="flex items-center gap-1 rounded-lg border p-2"
              style={{ borderColor: active ? 'var(--color-accent)' : 'var(--color-border)' }}>
              {isRenaming ? (
                <input autoFocus value={renaming.value} maxLength={MAX_NAME} aria-label={t('permission.presetManager.name')}
                  onChange={event => setRenaming({ id: item.id, value: event.target.value })}
                  onBlur={() => void commitRename()}
                  onKeyDown={event => {
                    if (event.key === 'Enter') { event.preventDefault(); void commitRename(); }
                    if (event.key === 'Escape') { event.stopPropagation(); setRenaming(null); }
                  }}
                  className="min-w-0 flex-1 rounded border bg-transparent px-2 py-1 text-sm font-medium"
                  style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-primary)' }} />
              ) : (
                <button type="button" disabled={locked} aria-pressed={active} onClick={() => { if (!active) void onApply(item.id); }}
                  title={t('permission.presetManager.use')}
                  className="flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2 py-1 text-left disabled:opacity-50">
                  <span className="truncate text-sm font-medium">{display.name}</span>
                  {active && <Check className="h-4 w-4 shrink-0" style={{ color: 'var(--color-accent)' }} />}
                </button>
              )}
              <button type="button" disabled={locked} onClick={() => setEditingId(item.id)} title={t('permission.editor.edit')}
                aria-label={`${t('permission.editor.edit')} ${display.name}`} className={iconButton}><Pencil className="h-4 w-4" /></button>
              <button type="button" disabled={locked} onClick={() => setRenaming({ id: item.id, value: item.name || display.name })}
                title={t('permission.editor.rename')} aria-label={`${t('permission.editor.rename')} ${display.name}`} className={iconButton}>
                <PencilLine className="h-4 w-4" /></button>
              <button type="button" disabled={locked} onClick={() => void duplicate(item)} title={t('permission.editor.duplicate')}
                aria-label={`${t('permission.editor.duplicate')} ${display.name}`} className={iconButton}><Copy className="h-4 w-4" /></button>
              {!item.builtin && (
                <button type="button" disabled={locked} onClick={() => void remove(item)} title={t('permission.presetManager.delete')}
                  aria-label={`${t('permission.presetManager.delete')} ${display.name}`} className={iconButton} style={{ color: 'var(--color-danger)' }}>
                  <Trash2 className="h-4 w-4" /></button>
              )}
            </div>
          );
        })}
      </div>
      {busy && <Loader2 className="h-4 w-4 animate-spin" />}

      {editing && (
        <PresetDetail
          preset={editing}
          active={activePreset === editing.id}
          onClose={() => setEditingId(null)}
          onSave={async next => persist(presets.map(item => (item.id === next.id ? next : item)))}
          onUse={() => onApply(editing.id)}
        />
      )}
    </div>
  );
}

/** 单个预设的详情页：级别、描述，以及（对所有预设共用的）工具权限与终端命令规则。 */
function PresetDetail({ preset, active, onClose, onSave, onUse }: {
  preset: PermissionPresetDefinition;
  active: boolean;
  onClose: () => void;
  onSave: (next: PermissionPresetDefinition) => Promise<boolean>;
  onUse: () => Promise<void> | void;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState(preset);
  const [saving, setSaving] = useState(false);
  const display = presetDisplay(preset);
  const dirty = draft.description !== preset.description || draft.level !== preset.level;

  const save = async () => {
    setSaving(true);
    try { await onSave(draft); } finally { setSaving(false); }
  };

  return (
    <FullscreenEditor
      title={display.name}
      dirty={dirty}
      busy={saving}
      onSave={save}
      onClose={onClose}
      actions={
        <button type="button" disabled={saving || dirty || active} onClick={() => void onUse()}
          className="themed-btn-secondary rounded-lg px-3 py-2 text-sm disabled:opacity-50">
          {active ? t('permission.presetManager.inUse') : t('permission.presetManager.use')}
        </button>
      }
    >
      <section className="space-y-3 rounded-lg border p-3" style={{ borderColor: 'var(--color-border)' }}>
        <label className="flex items-center gap-2 text-sm">
          <span className="shrink-0 font-medium">{t('permission.presetManager.level')}</span>
          <HelpTip>{t('permission.presetManager.levelNote')}</HelpTip>
          {preset.builtin ? (
            <span className="opacity-80">{t(`permission.preset.${preset.level}`)}</span>
          ) : (
            <select value={draft.level} disabled={saving}
              onChange={event => setDraft({ ...draft, level: event.target.value as BuiltinLevel })}
              className="min-w-0 flex-1 rounded border bg-transparent px-2 py-1"
              style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-primary)' }}>
              {BUILTIN_LEVELS.map(level => <option key={level} value={level}>{t(`permission.preset.${level}`)}</option>)}
            </select>
          )}
        </label>
        {!preset.builtin && draft.level === 'full_access' && (
          <p role="note" className="text-xs" style={{ color: 'var(--color-warning)' }}>{t('permission.presetManager.fullAccessWarning')}</p>
        )}
        <label className="block text-sm">
          <span className="font-medium">{t('permission.presetManager.description')}</span>
          <textarea value={draft.description} maxLength={MAX_DESCRIPTION} disabled={saving} rows={2}
            placeholder={preset.builtin ? presetDisplay(preset).description : t('permission.presetManager.descriptionPlaceholder')}
            onChange={event => setDraft({ ...draft, description: event.target.value })}
            className="mt-1 w-full resize-y rounded border bg-transparent px-2 py-1 text-xs"
            style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-secondary)' }} />
        </label>
      </section>

      <div className="flex items-center gap-1 text-xs opacity-80">
        {t('permission.editor.sharedRules')}
        <HelpTip>{t('permission.editor.sharedRulesHint')}</HelpTip>
      </div>
      <ToolPermissionsEntry />
    </FullscreenEditor>
  );
}
