import { ClipboardPaste, X } from 'lucide-react';
import {
  resolveClipboardPermissionRequest,
  setClipboardReadAlwaysAllowed,
} from '../../services/clipboardService';
import { useI18n } from '../../i18n';

interface ClipboardPermissionDialogProps {
  onClose: () => void;
}

export function ClipboardPermissionDialog({ onClose }: ClipboardPermissionDialogProps) {
  const { t } = useI18n();
  const submit = (decision: 'allow' | 'always_allow' | 'deny') => {
    if (decision === 'always_allow') {
      setClipboardReadAlwaysAllowed(true);
    }
    resolveClipboardPermissionRequest(decision);
    onClose();
  };

  return (
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 9030 }}
      onClick={(event) => event.target === event.currentTarget && submit('deny')}
    >
      <div className="modal-content modal-surface glass-dialog w-full max-w-md overflow-hidden">
        <div className="flex items-center gap-3 border-b px-5 py-4" style={{ borderColor: 'var(--color-border)' }}>
          <div className="glass-icon-well rounded-md p-2">
            <ClipboardPaste className="h-5 w-5" style={{ color: 'var(--color-accent)' }} />
          </div>
          <div className="min-w-0 flex-1">
            <h3 className="text-[15px] font-semibold" style={{ color: 'var(--color-text-primary)' }}>
              {t('clipboard.title')}
            </h3>
            <p className="text-[12px]" style={{ color: 'var(--color-text-secondary)' }}>
              {t('clipboard.description')}
            </p>
          </div>
          <button
            className="rounded-md p-1.5 transition-fast hover:bg-black/5 dark:hover:bg-white/5"
            onClick={() => submit('deny')}
            type="button"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="px-5 py-4 text-[13px] leading-5" style={{ color: 'var(--color-text-secondary)' }}>
          {t('clipboard.nativeNote')}
        </div>

        <div className="flex justify-end gap-2 border-t px-5 py-4" style={{ borderColor: 'var(--color-border)' }}>
          <button
            className="rounded-md px-3 py-2 text-[13px] transition-fast hover:bg-black/5 dark:hover:bg-white/5"
            style={{ color: 'var(--color-text-secondary)' }}
            onClick={() => submit('deny')}
            type="button"
          >
            {t('clipboard.deny')}
          </button>
          <button
            className="glass-button rounded-md px-3 py-2 text-[13px] transition-fast"
            style={{ color: 'var(--color-text-primary)' }}
            onClick={() => submit('allow')}
            type="button"
          >
            {t('clipboard.allowThisTime')}
          </button>
          <button
            className="rounded-md px-3 py-2 text-[13px] font-medium transition-fast"
            style={{ backgroundColor: 'var(--color-text-primary)', color: 'var(--color-bg-canvas)' }}
            onClick={() => submit('always_allow')}
            type="button"
          >
            {t('clipboard.alwaysAllow')}
          </button>
        </div>
      </div>
    </div>
  );
}
