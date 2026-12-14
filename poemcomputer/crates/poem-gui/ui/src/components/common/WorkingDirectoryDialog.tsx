import { SettingsFieldHelp } from '../settings/SettingsFieldHelp';
import { createPortal } from 'react-dom';
import { FolderOpen, X } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { useI18n } from '../../i18n';
import { cleanWorkspacePath } from '../../utils/path';

interface WorkingDirectoryDialogProps {
  title: string;
  description?: string;
  initialPath?: string;
  allowEmpty?: boolean;
  emptyText?: string;
  onConfirm: (path: string | null) => void;
  onCancel: () => void;
}

export function WorkingDirectoryDialog({
  title,
  description,
  initialPath = '',
  allowEmpty = false,
  emptyText,
  onConfirm,
  onCancel,
}: WorkingDirectoryDialogProps) {
  const { t } = useI18n();
  const [path, setPath] = useState(initialPath);
  const [browsing, setBrowsing] = useState(false);

  useEffect(() => {
    setPath(cleanWorkspacePath(initialPath));
  }, [initialPath]);

  const browse = async () => {
    setBrowsing(true);
    try {
      const selected = await invoke<string | null>('select_working_directory');
      if (selected) setPath(cleanWorkspacePath(selected));
    } finally {
      setBrowsing(false);
    }
  };

  const normalizedPath = cleanWorkspacePath(path);
  const canConfirm = allowEmpty || normalizedPath.length > 0;

  return createPortal(
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 9030 }}
      onClick={(event) => event.target === event.currentTarget && onCancel()}
    >
      <div className="modal-content modal-surface glass-dialog w-full max-w-xl overflow-hidden overlay-scroll">
        <div
          className="flex items-center gap-2 p-4"
          style={{
            borderBottom: '1px solid var(--glass-border)',
            color: 'var(--color-text-primary)',
          }}
        >
          <FolderOpen className="h-5 w-5" style={{ color: 'var(--color-accent)' }} />
          <h2 className="text-lg font-semibold">{title}</h2>
          <button
            type="button"
            onClick={onCancel}
            className="ml-auto rounded p-2 transition-fast hover:bg-black/5 dark:hover:bg-white/5"
            style={{ color: 'var(--color-text-secondary)' }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-3 p-4">
          {description && (
            <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
              {description}
            </p>
          )}

          <div
            className="glass-inset rounded-lg p-3"
          >
            <label className="mb-2 block text-xs font-medium" style={{ color: 'var(--color-text-secondary)' }}>
              {t('gui.workingDirectoryPath')}
            </label>
            <div className="flex flex-col gap-2 sm:flex-row">
              <SettingsFieldHelp helpId="WorkingDirectoryDialog:field0"><input
                autoFocus
                value={path}
                onChange={(event) => setPath(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && canConfirm) {
                    onConfirm(normalizedPath || null);
                  }
                  if (event.key === 'Escape') {
                    onCancel();
                  }
                }}
                className="min-w-0 flex-1 rounded-lg border px-3 py-2 text-sm outline-none"
                placeholder={t('gui.workingDirectoryExample')}
                style={{
                  backgroundColor: 'color-mix(in srgb, var(--color-bg-canvas) 46%, transparent)',
                  borderColor: 'var(--color-border)',
                  color: 'var(--color-text-primary)',
                }}
              /></SettingsFieldHelp>
              <SettingsFieldHelp helpId="WorkingDirectoryDialog:action1" choice><button
                type="button"
                onClick={browse}
                disabled={browsing}
                className="inline-flex items-center justify-center gap-2 rounded-lg px-4 py-2 text-sm transition-all disabled:opacity-60"
                style={{
                  backgroundColor: 'rgba(59, 130, 246, 0.1)',
                  color: 'var(--color-accent)',
                }}
              >
                <FolderOpen className="h-4 w-4" />
                {browsing ? t('common.selecting') : t('gui.browse')}
              </button></SettingsFieldHelp>
            </div>
            <p className="mt-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {t('gui.workingDirectoryHelp')}
            </p>
          </div>
        </div>

        <div
          className="flex flex-col gap-2 p-4 sm:flex-row sm:items-center sm:justify-between"
          style={{ borderTop: '1px solid var(--glass-border)' }}
        >
          {allowEmpty ? (
            <SettingsFieldHelp helpId="WorkingDirectoryDialog:action2" choice><button
              type="button"
                onClick={() => onConfirm(null)}
              className="glass-button rounded-lg px-4 py-2 text-sm transition-all"
              style={{
                color: 'var(--color-text-secondary)',
              }}
            >
              {emptyText}
            </button></SettingsFieldHelp>
          ) : (
            <span />
          )}
          <div className="flex flex-col gap-2 sm:flex-row">
            <button
              type="button"
              onClick={onCancel}
              className="glass-button rounded-lg px-4 py-2 text-sm transition-all"
              style={{
                color: 'var(--color-text-secondary)',
              }}
            >
              {t('common.cancel')}
            </button>
            <SettingsFieldHelp helpId="WorkingDirectoryDialog:action4" choice><button
              type="button"
              onClick={() => onConfirm(normalizedPath || null)}
              disabled={!canConfirm}
              className="rounded-lg px-4 py-2 text-sm transition-all disabled:opacity-60"
              style={{ backgroundColor: 'var(--color-accent)', color: 'white' }}
            >
              {t('common.confirm')}
            </button></SettingsFieldHelp>
          </div>
        </div>
      </div>
    </div>,
    document.body,
  );
}
