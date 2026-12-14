import { Shield, CheckCircle2, XCircle } from 'lucide-react';
import { useI18n } from '../../i18n';
import { StructuredToolValue } from './StructuredToolValue';

export function PermissionDialog({ request, onSubmit }: { request: any; onSubmit: (decision: string) => void }) {
  const { t } = useI18n();
  return (
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 10000 }}
    >
      <div
        className="modal-content glass-dialog w-full max-w-md rounded-xl p-6"
      >
        {/* Header */}
        <div className="flex items-center gap-3 mb-4">
          <Shield className="w-6 h-6" style={{ color: 'var(--color-accent)' }} />
          <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>
            {t('permission.title')}
          </h3>
        </div>

        {/* Content */}
        <div className="mb-4">
          <div className="mb-3">
            <span className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
              {t('permission.tool')}:
            </span>
            <span className="ml-2 font-medium" style={{ color: 'var(--color-accent)' }}>
              {request.toolName}
            </span>
          </div>

          <div className="mb-3">
            <span className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
              {t('permission.reason')}:
            </span>
            <div
              className="glass-inset mt-1 p-2 rounded text-sm"
              style={{ color: 'var(--color-text-primary)' }}
            >
              {request.reason || t('common.noReason')}
            </div>
          </div>

          {Object.keys(request.parameters || {}).length > 0 && (
            <div>
              <span className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
                {t('common.parameters')}:
              </span>
              <div
                className="glass-inset mt-1 p-2 rounded text-xs overflow-auto max-h-64"
                style={{ color: 'var(--color-text-primary)' }}
              >
                <StructuredToolValue value={request.parameters} />
              </div>
            </div>
          )}
        </div>

        {/* Actions */}
        <div className="flex gap-2">
          <button
            onClick={() => onSubmit('deny')}
            className="flex-1 flex items-center justify-center gap-2 px-4 py-2 rounded-lg transition-all"
            style={{
              backgroundColor: 'rgba(239, 68, 68, 0.1)',
              border: '1px solid rgba(239, 68, 68, 0.2)',
              color: 'var(--color-danger)',
            }}
          >
            <XCircle className="w-4 h-4" />
            {t('permission.deny')}
          </button>
          <button
            onClick={() => onSubmit('allow')}
            className="flex-1 flex items-center justify-center gap-2 px-4 py-2 rounded-lg transition-all"
            style={{
              backgroundColor: 'rgba(16, 185, 129, 0.1)',
              border: '1px solid rgba(16, 185, 129, 0.2)',
              color: 'var(--color-success)',
            }}
          >
            <CheckCircle2 className="w-4 h-4" />
            {t('permission.allow')}
          </button>
        </div>
      </div>
    </div>
  );
}
