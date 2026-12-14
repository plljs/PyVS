import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { CircleHelp } from 'lucide-react';
import { useI18n } from '../../i18n';

interface Props {
  /** 说明内容：把原来页面上的大段文字收进这个“?”按钮。 */
  children: ReactNode;
  /** 无障碍名称，默认“说明”。 */
  label?: string;
}

/** 轻量说明气泡：点击 ? 展开，再点、点外面或按 Esc 收起。不依赖设置帮助的哈希词条。 */
export function HelpTip({ children, label }: Props) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLSpanElement>(null);
  const bodyId = useId();

  useEffect(() => {
    if (!open) return;
    const onPointer = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      // 只关气泡：不让 Esc 继续冒泡去关外层的全屏弹窗。
      event.stopPropagation();
      setOpen(false);
    };
    document.addEventListener('pointerdown', onPointer);
    document.addEventListener('keydown', onKey, true);
    return () => { document.removeEventListener('pointerdown', onPointer); document.removeEventListener('keydown', onKey, true); };
  }, [open]);

  return (
    <span ref={root} className="relative inline-flex align-middle">
      <button type="button" aria-label={label || t('permission.editor.help')} aria-expanded={open} aria-controls={open ? bodyId : undefined}
        onClick={() => setOpen(value => !value)}
        className="inline-flex h-5 w-5 items-center justify-center rounded-full opacity-60 hover:opacity-100">
        <CircleHelp className="h-4 w-4" />
      </button>
      {open && (
        <span id={bodyId} role="note"
          className="glass-surface absolute left-0 top-full z-50 mt-1 w-72 max-w-[80vw] rounded-lg border p-3 text-left text-xs font-normal leading-relaxed shadow-dropdown"
          style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-secondary)' }}>
          {children}
        </span>
      )}
    </span>
  );
}
