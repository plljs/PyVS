import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { invoke } from '@tauri-apps/api/core';
import { Download, FileText, FileJson, X } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useSessionStore } from '../../stores/useSessionStore';
import { useConfigStore } from '../../stores/useConfigStore';
import { formatInvokeError } from '../../utils/errors';
import { SessionBundleImport } from './SessionBundleImport';

interface ExportDialogProps {
  onClose: () => void;
}

export function ExportDialog({ onClose }: ExportDialogProps) {
  const [format, setFormat] = useState<'markdown' | 'json' | 'text'>('markdown');
  const [exporting, setExporting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [error, setError] = useState('');
  const pending = useRef(false), alive = useRef(true);
  const [origin] = useState(() => {
    const session = useSessionStore.getState().currentSession;
    return { sessionId: session?.id, workspace: session?.working_directory || useConfigStore.getState().config?.working_directory || '' };
  });
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const { t } = useI18n();

  const handleExport = async () => {
    if (pending.current || importing || !origin.sessionId) return;
    pending.current = true; setExporting(true); setError('');
    try {
      const exported = await invoke<ExportedSession>('export_current_session', { format, sessionId: origin.sessionId });
      if (!alive.current) return;
      const blob = new Blob([exported.content], { type: exported.mime_type });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = exported.filename;
      document.body.appendChild(a); a.click(); a.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
      onClose();
    } catch (failure) {
      if (alive.current) setError(formatInvokeError(failure));
    } finally {
      pending.current = false; if (alive.current) setExporting(false);
    }
  };

  return createPortal(
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 9020 }}
      onClick={(e) => e.target === e.currentTarget && !exporting && !importing && onClose()}
    >
      <div
        className="modal-content modal-surface glass-dialog w-full max-w-md p-5 overlay-scroll"
      >
        <div className="flex items-center justify-between mb-4">
          <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>
            {t('sessionBundle.title')}
          </h3>
          <button onClick={onClose} disabled={exporting || importing} className="p-2 rounded-lg">
            <X className="w-5 h-5" style={{ color: 'var(--color-text-secondary)' }} />
          </button>
        </div>

        <div className="space-y-3 mb-4">
          {[
            { id: 'markdown', label: 'Markdown', icon: <FileText className="w-4 h-4" />, desc: t('export.markdownDesc') },
            { id: 'json', label: 'JSON', icon: <FileJson className="w-4 h-4" />, desc: t('export.jsonDesc') },
            { id: 'text', label: t('export.plainText'), icon: <Download className="w-4 h-4" />, desc: t('export.plainTextDesc') },
          ].map((option) => (
            <button
              key={option.id}
              disabled={exporting || importing}
              onClick={() => setFormat(option.id as any)}
              className="w-full flex items-center gap-3 p-3 rounded-lg transition-all"
              style={{
                backgroundColor: format === option.id ? 'var(--color-accent)' : 'color-mix(in srgb, var(--color-bg-canvas) 36%, transparent)',
                border: format === option.id ? '1px solid color-mix(in srgb, var(--color-accent) 72%, white 28%)' : '1px solid var(--glass-border)',
                boxShadow: format === option.id ? '0 10px 24px color-mix(in srgb, var(--color-accent) 22%, transparent)' : 'inset 0 1px 0 var(--glass-border-highlight)',
                color: format === option.id ? 'white' : 'var(--color-text-primary)',
              }}
            >
              {option.icon}
              <div className="flex-1">
                <div className="font-medium text-sm">{option.label}</div>
                <div className="text-xs" style={{ color: format === option.id ? 'white' : 'var(--color-text-secondary)' }}>
                  {option.desc}
                </div>
              </div>
            </button>
          ))}
        </div>

        <div className="text-sm mb-4" style={{ color: 'var(--color-text-secondary)' }}>
          {t('export.description')}
        </div>
        {error && <p role="alert" className="mb-3 break-words text-sm text-red-500">{error}</p>}

        <button
          onClick={handleExport}
          disabled={exporting || importing || !origin.sessionId}
          className="w-full flex items-center justify-center gap-2 px-4 py-2 rounded-lg disabled:opacity-50"
          style={{ backgroundColor: 'var(--color-accent)', color: 'white' }}
        >
          <Download className="w-4 h-4" />
          {exporting ? t('export.exporting') : t('export.export')}
        </button>
        <SessionBundleImport workspace={origin.workspace} disabled={exporting || importing} onBusyChange={setImporting} onComplete={onClose} />
      </div>
    </div>,
    document.body
  );
}

interface ExportedSession {
  filename: string;
  mime_type: string;
  content: string;
}
