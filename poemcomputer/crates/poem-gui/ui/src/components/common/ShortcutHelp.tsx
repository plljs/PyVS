import { X, Keyboard } from 'lucide-react';
import { createPortal } from 'react-dom';
import { useI18n } from '../../i18n';

interface ShortcutHelpProps {
  onClose: () => void;
}

export function ShortcutHelp({ onClose }: ShortcutHelpProps) {
  const { t } = useI18n();
  const shortcuts = [
    { keys: 'Ctrl + N', action: t('shortcut.newSession') },
    { keys: 'Ctrl + B', action: t('shortcut.toggleSidebar') },
    { keys: 'Ctrl + ,', action: t('shortcut.openSettings') },
    { keys: 'Ctrl + K', action: t('shortcut.searchSessions') },
    { keys: 'Ctrl + Shift + Delete', action: t('shortcut.clearConversation') },
    { keys: 'Enter', action: t('shortcut.sendMessage') },
    { keys: 'Shift + Enter', action: t('shortcut.newline') },
    { keys: 'Esc', action: t('shortcut.closeDialog') },
  ];

  return createPortal(
    <div
      className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
      style={{ zIndex: 9020 }}
      onClick={(e) => e.target === e.currentTarget && onClose()}
    >
      <div
        className="modal-content modal-surface glass-dialog w-full max-w-md p-5 overlay-scroll"
      >
        {/* Header */}
        <div className="flex items-center gap-3 mb-4">
          <Keyboard className="w-5 h-5" style={{ color: 'var(--color-accent)' }} />
          <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>
            {t('shortcut.title')}
          </h3>
          <button onClick={onClose} className="ml-auto p-2 rounded-lg">
            <X className="w-5 h-5" style={{ color: 'var(--color-text-secondary)' }} />
          </button>
        </div>

        {/* Shortcuts list */}
        <div className="space-y-2">
          {shortcuts.map((shortcut, index) => (
            <div
              key={index}
              className="glass-inset flex items-center justify-between px-3 py-2 rounded-lg"
            >
              <span className="text-sm" style={{ color: 'var(--color-text-primary)' }}>
                {shortcut.action}
              </span>
              <kbd
                className="glass-chip px-2 py-1 rounded text-xs font-mono"
                style={{
                  color: 'var(--color-text-secondary)',
                }}
              >
                {shortcut.keys}
              </kbd>
            </div>
          ))}
        </div>
      </div>
    </div>,
    document.body
  );
}
