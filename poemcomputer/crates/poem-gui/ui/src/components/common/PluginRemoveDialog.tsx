import { useEffect, useRef, useState } from 'react';
import { Trash2, Archive } from 'lucide-react';

export type PluginDataChoice = 'keep' | 'purge';

interface Props {
  /** Display name of the plugin being removed. */
  pluginName: string;
  busy?: boolean;
  onConfirm: (choice: PluginDataChoice) => void;
  onCancel: () => void;
}

const COPY = {
  zh: {
    title: (name: string) => `卸载 ${name}`,
    body: '插件程序会被移到恢复目录。它自己的设置和审计记录（插件数据）怎么处理？',
    keep: '保留数据（推荐）',
    keepDesc: '之后重新安装会自动找回设置。为安全起见，“启用”和“允许桌面范围”这类开关会被重置为关闭，需要你重新打开。',
    purge: '同时清除数据',
    purgeDesc: '立即永久删除插件的设置和审计记录，无法恢复。',
    confirmKeep: '卸载并保留数据',
    confirmPurge: '卸载并清除数据',
    cancel: '取消',
  },
  en: {
    title: (name: string) => `Uninstall ${name}`,
    body: 'The plugin program is moved to the recovery folder. What should happen to its own settings and audit log (plugin data)?',
    keep: 'Keep data (recommended)',
    keepDesc: 'A later reinstall finds the settings again. For safety, switches such as “enabled” and “allow desktop scope” are reset to off and you turn them on again yourself.',
    purge: 'Also delete data',
    purgeDesc: 'Permanently deletes the plugin’s settings and audit log now. This cannot be undone.',
    confirmKeep: 'Uninstall and keep data',
    confirmPurge: 'Uninstall and delete data',
    cancel: 'Cancel',
  },
};

/**
 * Asks how to treat a plugin's data when it is removed. "Keep" is the default and the safe choice;
 * the destructive choice needs a second, explicitly different confirm button.
 */
export function PluginRemoveDialog({ pluginName, busy = false, onConfirm, onCancel }: Props) {
  const [choice, setChoice] = useState<PluginDataChoice>('keep');
  const cancelRef = useRef<HTMLButtonElement>(null);
  const t = /^zh/i.test(navigator.language || '') ? COPY.zh : COPY.en;

  useEffect(() => {
    cancelRef.current?.focus();
    const onKey = (event: KeyboardEvent) => { if (event.key === 'Escape' && !busy) onCancel(); };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [busy, onCancel]);

  const option = (value: PluginDataChoice, label: string, desc: string, icon: React.ReactNode) => (
    <label
      className="flex cursor-pointer items-start gap-3 rounded-lg border p-3"
      style={{ borderColor: choice === value ? 'var(--color-accent)' : 'var(--color-border)' }}
    >
      <input type="radio" name="plugin-data" value={value} checked={choice === value} disabled={busy} onChange={() => setChoice(value)} className="mt-1" />
      <span className="mt-0.5 shrink-0">{icon}</span>
      <span>
        <span className="block text-sm font-medium" style={{ color: value === 'purge' ? 'var(--color-danger)' : 'var(--color-text-primary)' }}>{label}</span>
        <span className="mt-1 block text-xs" style={{ color: 'var(--color-text-secondary)' }}>{desc}</span>
      </span>
    </label>
  );

  return (
    <div className="fixed inset-0 flex items-center justify-center p-4 modal-overlay" style={{ zIndex: 10003 }} role="alertdialog" aria-modal="true" aria-labelledby="plugin-remove-title">
      <div className="modal-content glass-dialog w-full max-w-lg rounded-xl p-6">
        <h3 id="plugin-remove-title" className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t.title(pluginName)}</h3>
        <p className="mt-2 text-sm" style={{ color: 'var(--color-text-secondary)' }}>{t.body}</p>
        <div className="mt-4 space-y-2" role="radiogroup">
          {option('keep', t.keep, t.keepDesc, <Archive className="h-4 w-4" />)}
          {option('purge', t.purge, t.purgeDesc, <Trash2 className="h-4 w-4" style={{ color: 'var(--color-danger)' }} />)}
        </div>
        <div className="mt-5 flex justify-end gap-2">
          <button ref={cancelRef} type="button" disabled={busy} className="rounded-md border px-3 py-2 text-sm" onClick={onCancel}>{t.cancel}</button>
          <button
            type="button"
            disabled={busy}
            className="rounded-md px-3 py-2 text-sm text-white disabled:opacity-60"
            style={{ backgroundColor: choice === 'purge' ? 'var(--color-danger)' : 'var(--color-accent)' }}
            onClick={() => onConfirm(choice)}
          >
            {choice === 'purge' ? t.confirmPurge : t.confirmKeep}
          </button>
        </div>
      </div>
    </div>
  );
}
