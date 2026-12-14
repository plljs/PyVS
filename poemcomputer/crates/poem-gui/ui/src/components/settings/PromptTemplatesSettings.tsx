import { registerSettingsEditor } from './settingsDrafts';
import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useState, useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useUIStore } from '../../stores/useUIStore';
import { Plus, Trash2, Edit2, Copy, Loader2, FileText } from 'lucide-react';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';

interface PromptTemplate {
  id: string;
  name: string;
  category: string;
  content: string;
  description: string;
}

interface TemplateForm {
  id?: string;
  name: string;
  category: string;
  content: string;
  description: string;
}

const emptyForm: TemplateForm = {
  name: '', category: '', content: '', description: '',
};

export function PromptTemplatesSettings() {
  const { addToast } = useUIStore();
  const { t } = useI18n();
  const [templates, setTemplates] = useState<PromptTemplate[]>([]);
  const [loading, setLoading] = useState(true);
  const [showForm, setShowForm] = useState(false);
  const [form, setForm] = useState<TemplateForm>(emptyForm);
  const allCategory = t('prompts.categoryAll');
  const [filter, setFilter] = useState<string | null>(null);

  const loadTemplates = async () => {
    try {
      const list = await invoke<PromptTemplate[]>('list_prompt_templates');
      setTemplates(list);
    } catch (error) {
      addToast({ type: 'error', message: t('prompts.loadFailed', { error: formatInvokeError(error) }) });
    }
    setLoading(false);
  };

  useEffect(() => {
    loadTemplates();
  }, []);

  const categories: (string | null)[] = [null, ...Array.from(new Set(templates.map(template => template.category)))];
  const filtered = filter === null ? templates : templates.filter(template => template.category === filter);

  const handleSave = async (propagate = false) => {
    if (!form.name.trim() || !form.content.trim()) {
      addToast({ type: 'warning', message: t('prompts.required') });
      if (propagate) throw new Error(t('prompts.required'));
      return;
    }
    const template: PromptTemplate = {
      id: form.id || crypto.randomUUID(),
      name: form.name.trim(),
      category: form.category.trim() || t('prompts.categoryGeneral'),
      content: form.content,
      description: form.description.trim(),
    };
    try {
      await invoke('save_prompt_template', { template });
      await loadTemplates();
      setForm(emptyForm);
      setShowForm(false);
      addToast({ type: 'success', message: t('prompts.saved') });
    } catch (error) {
      addToast({ type: 'error', message: t('prompts.saveFailed', { error: formatInvokeError(error) }) });
      if (propagate) throw error;
    }
  };

  const original = templates.find(template => template.id === form.id);
  const formDirty = showForm && (form.id ? JSON.stringify(form) !== JSON.stringify(original) : Boolean(form.name || form.content || form.category || form.description));
  useEffect(() => registerSettingsEditor('prompt-template', {
    dirty: formDirty,
    validate: () => { if (!form.name.trim() || !form.content.trim()) throw new Error(t('prompts.required')); },
    save: () => handleSave(true),
    discard: () => { setForm(emptyForm); setShowForm(false); },
  }), [form, formDirty, showForm, templates]);

  const handleEdit = (t: PromptTemplate) => {
    setForm({ id: t.id, name: t.name, category: t.category, content: t.content, description: t.description });
    setShowForm(true);
  };

  const handleDelete = async (id: string) => {
    try {
      await invoke('delete_prompt_template', { templateId: id });
      setTemplates(prev => prev.filter(t => t.id !== id));
      addToast({ type: 'success', message: t('prompts.deleted') });
    } catch (error) {
      addToast({ type: 'error', message: t('prompts.deleteFailed', { error: formatInvokeError(error) }) });
    }
  };

  const handleCopy = async (content: string) => {
    await navigator.clipboard.writeText(content);
    addToast({ type: 'success', message: t('prompts.copied') });
  };

  if (loading) {
    return (
      <div className="flex items-center justify-center py-12">
        <Loader2 className="w-6 h-6 animate-spin" style={{ color: 'var(--color-accent)' }} />
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('prompts.title')}<SettingsHelpIcon helpId="PromptTemplatesSettings:section0" /></h3>
        <SettingsFieldHelp helpId="PromptTemplatesSettings:action0" choice><button
          onClick={() => { setForm(emptyForm); setShowForm(!showForm); }}
          className="flex items-center gap-1 px-3 py-1.5 rounded-lg text-sm"
          style={{ backgroundColor: 'var(--color-accent)', color: 'white' }}
        >
          <Plus className="w-4 h-4" />
          {t('prompts.newTemplate')}
        </button></SettingsFieldHelp>
      </div>

      {showForm && (
        <div className="p-4 rounded-lg space-y-3" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <div className="grid grid-cols-2 gap-3">
            <SettingsFieldHelp helpId="PromptTemplatesSettings:0"><input
              placeholder={t('prompts.namePlaceholder')}
              value={form.name}
              onChange={e => setForm({ ...form, name: e.target.value })}
              className="px-3 py-2 rounded-lg text-sm"
              style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-primary)' }}
            /></SettingsFieldHelp>
            <SettingsFieldHelp helpId="PromptTemplatesSettings:1"><input
              placeholder={t('prompts.categoryPlaceholder')}
              value={form.category}
              onChange={e => setForm({ ...form, category: e.target.value })}
              className="px-3 py-2 rounded-lg text-sm"
              style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-primary)' }}
            /></SettingsFieldHelp>
          </div>
          <SettingsFieldHelp helpId="PromptTemplatesSettings:2"><input
            placeholder={t('prompts.descriptionPlaceholder')}
            value={form.description}
            onChange={e => setForm({ ...form, description: e.target.value })}
            className="w-full px-3 py-2 rounded-lg text-sm"
            style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-primary)' }}
          /></SettingsFieldHelp>
          <SettingsFieldHelp helpId="PromptTemplatesSettings:3"><textarea
            placeholder={t('prompts.contentPlaceholder')}
            value={form.content}
            onChange={e => setForm({ ...form, content: e.target.value })}
            rows={5}
            className="w-full px-3 py-2 rounded-lg text-sm font-mono"
            style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-primary)' }}
          /></SettingsFieldHelp>
          <SettingsFieldHelp helpId="PromptTemplatesSettings:action1" choice><button
            onClick={() => void handleSave()}
            className="w-full py-2 rounded-lg text-sm"
            style={{ backgroundColor: 'var(--color-accent)', color: 'white' }}
          >
            {form.id ? t('common.update') : t('common.create')}
          </button></SettingsFieldHelp>
        </div>
      )}

      {/* 分类筛选 */}
      <div className="flex gap-2 flex-wrap">
        {categories.map(cat => (
          <SettingsFieldHelp helpId="PromptTemplatesSettings:action2" key={cat === null ? 'all' : `category:${cat}`} choice><button
            key={cat === null ? 'all' : `category:${cat}`}
            onClick={() => setFilter(cat)}
            className="px-3 py-1 rounded-full text-xs transition-all"
            style={{
              backgroundColor: filter === cat ? 'var(--color-accent)' : 'var(--color-bg-main)',
              color: filter === cat ? 'white' : 'var(--color-text-secondary)',
            }}
          >
            {cat ?? allCategory}
          </button></SettingsFieldHelp>
        ))}
      </div>

      {/* 模板列表 */}
      <div className="space-y-2">
        {filtered.map(t => (
          <div key={t.id} className="p-3 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div className="flex items-center justify-between mb-1">
              <div className="flex items-center gap-2">
                <FileText className="w-4 h-4" style={{ color: 'var(--color-accent)' }} />
                <span className="font-medium text-sm" style={{ color: 'var(--color-text-primary)' }}>{t.name}</span>
                <span className="text-xs px-2 py-0.5 rounded" style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-secondary)' }}>
                  {t.category}
                </span>
              </div>
              <div className="flex gap-1">
                <SettingsFieldHelp helpId="PromptTemplatesSettings:action3" choice><button onClick={() => handleCopy(t.content)} className="p-1.5 rounded" style={{ color: 'var(--color-text-secondary)' }}>
                  <Copy className="w-3.5 h-3.5" />
                </button></SettingsFieldHelp>
                <SettingsFieldHelp helpId="PromptTemplatesSettings:action4" choice><button onClick={() => handleEdit(t)} className="p-1.5 rounded" style={{ color: 'var(--color-text-secondary)' }}>
                  <Edit2 className="w-3.5 h-3.5" />
                </button></SettingsFieldHelp>
                <SettingsFieldHelp helpId="PromptTemplatesSettings:action5" choice><button onClick={() => handleDelete(t.id)} className="p-1.5 rounded" style={{ color: 'var(--color-danger)' }}>
                  <Trash2 className="w-3.5 h-3.5" />
                </button></SettingsFieldHelp>
              </div>
            </div>
            {t.description && (
              <div className="text-xs mb-1" style={{ color: 'var(--color-text-secondary)' }}>{t.description}</div>
            )}
            <pre className="text-xs mt-1 p-2 rounded max-h-24 overflow-auto whitespace-pre-wrap" style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-secondary)' }}>
              {t.content}
            </pre>
          </div>
        ))}
      </div>

      {filtered.length === 0 && (
        <div className="text-center py-8" style={{ color: 'var(--color-text-secondary)' }}>
          {t('prompts.empty')}
        </div>
      )}
    </div>
  );
}
