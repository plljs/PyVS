import type { ReactNode } from 'react';
import { AlertTriangle, Trash2, X } from 'lucide-react';
import { useI18n } from '../../i18n';

interface ConfirmDialogProps {
  title: string;
  message: string;
  /** Optional extra content rendered below the message. */
  details?: ReactNode;
  confirmText?: string;
  cancelText?: string;
  danger?: boolean;
  loading?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDialog({
  title,
  message,
  details,
  confirmText,
  cancelText,
  danger = false,
  loading = false,
  onConfirm,
  onCancel,
}: ConfirmDialogProps) {
  const { t } = useI18n();
  const resolvedConfirmText = confirmText ?? t('common.confirm');
  const resolvedCancelText = cancelText ?? t('common.cancel');
  return (
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 10001 }}
      onClick={(e) => e.target === e.currentTarget && !loading && onCancel()}
    >
      <div
        className="modal-content glass-dialog w-full max-w-md rounded-xl p-6"
      >
        {/* Header */}
        <div className="flex items-center gap-3 mb-4">
          {danger ? (
            <div className="glass-icon-well p-2 rounded-lg" style={{ backgroundColor: 'rgba(239, 68, 68, 0.1)' }}>
              <AlertTriangle className="w-5 h-5" style={{ color: 'var(--color-danger)' }} />
            </div>
          ) : (
            <Trash2 className="w-5 h-5" style={{ color: 'var(--color-text-secondary)' }} />
          )}
          <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>
            {title}
          </h3>
          <button onClick={onCancel} disabled={loading} className="ml-auto p-2 rounded-lg disabled:opacity-50">
            <X className="w-5 h-5" style={{ color: 'var(--color-text-secondary)' }} />
          </button>
        </div>

        {/* Message */}
        <p className="text-sm mb-6" style={{ color: 'var(--color-text-secondary)' }}>
          {message}
        </p>
        {details}

        {/* Actions */}
        <div className="flex gap-2">
          <button
            onClick={onCancel}
            disabled={loading}
            className="glass-button flex-1 px-4 py-2 rounded-lg transition-all"
            style={{
              color: 'var(--color-text-secondary)',
            }}
          >
            {resolvedCancelText}
          </button>
          <button
            onClick={onConfirm}
            disabled={loading}
            className="flex-1 px-4 py-2 rounded-lg transition-all disabled:opacity-60"
            style={{
              backgroundColor: danger ? 'var(--color-danger)' : 'var(--color-accent)',
              color: 'white',
            }}
          >
            {loading ? `${resolvedConfirmText}...` : resolvedConfirmText}
          </button>
        </div>
      </div>
    </div>
  );
}
