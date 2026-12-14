import { useEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Loader2, X } from 'lucide-react';
import { useI18n } from '../../i18n';

// 弹窗可能嵌套（预设编辑里再打开工具权限）：只有最上面一层响应 Esc。
const openEditors: symbol[] = [];

interface Props {
  title: ReactNode;
  /** 标题下方的一行说明（例如“保存到个人默认，对所有项目生效”）。 */
  subtitle?: ReactNode;
  /** 有未保存的修改：关闭前需要确认。 */
  dirty: boolean;
  busy?: boolean;
  /** 禁用保存（例如校验没通过）。 */
  saveDisabled?: boolean;
  onSave: () => void | Promise<void>;
  /** 用户确认关闭（放弃修改）。 */
  onClose: () => void;
  /** 头部右侧的额外操作（导入、导出等）。 */
  actions?: ReactNode;
  children: ReactNode;
}

/**
 * 铺满整个窗口的编辑弹窗：独立编辑、统一的“保存 / 关闭”，有未保存修改时关闭会先确认。
 * 层级高于设置窗口，Esc 等同于点击关闭。
 */
export function FullscreenEditor({
  title, subtitle, dirty, busy = false, saveDisabled = false, onSave, onClose, actions, children,
}: Props) {
  const { t } = useI18n();
  const dialog = useRef<HTMLDivElement>(null);

  const requestClose = () => {
    if (busy) return;
    if (dirty && !window.confirm(t('permission.editor.discardConfirm'))) return;
    onClose();
  };

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    dialog.current?.focus();
    return () => previous?.focus?.();
  }, []);

  const self = useRef(Symbol('fullscreen-editor'));
  useEffect(() => {
    const id = self.current;
    openEditors.push(id);
    return () => { const index = openEditors.indexOf(id); if (index >= 0) openEditors.splice(index, 1); };
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || openEditors[openEditors.length - 1] !== self.current) return;
      event.stopPropagation();
      requestClose();
    };
    document.addEventListener('keydown', onKey, true);
    return () => document.removeEventListener('keydown', onKey, true);
  });

  return createPortal(
    <div
      ref={dialog}
      role="dialog"
      aria-modal="true"
      aria-label={typeof title === 'string' ? title : undefined}
      tabIndex={-1}
      className="fixed inset-0 flex flex-col outline-none"
      style={{ zIndex: 9100, backgroundColor: 'var(--color-bg-canvas)' }}
    >
      <header className="flex shrink-0 items-center justify-between gap-3 border-b px-5 py-3" style={{ borderColor: 'var(--color-border)' }}>
        <div className="min-w-0">
          <h2 className="truncate text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{title}</h2>
          {subtitle && <p className="mt-0.5 text-xs opacity-75">{subtitle}</p>}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {actions}
          <button type="button" disabled={busy || saveDisabled || !dirty} onClick={() => void onSave()}
            className="themed-btn-primary inline-flex items-center gap-2 rounded-lg px-3 py-2 text-sm disabled:opacity-50">
            {busy && <Loader2 className="h-4 w-4 animate-spin" />}{t('permission.editor.save')}
          </button>
          <button type="button" disabled={busy} onClick={requestClose} aria-label={t('permission.editor.close')}
            className="rounded-lg p-2 disabled:opacity-50">
            <X className="h-5 w-5" style={{ color: 'var(--color-text-secondary)' }} />
          </button>
        </div>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
        <div className="mx-auto w-full max-w-4xl space-y-4">{children}</div>
      </div>
    </div>,
    document.body,
  );
}
