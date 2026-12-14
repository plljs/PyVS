import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { translateCurrent, useI18n } from '../../i18n';

const HANDLE_WIDTH = 9;

interface ResizableWorkspaceProps {
  primary: ReactNode;
  secondary?: ReactNode;
  ratio: number;
  onRatioChange: (ratio: number) => void;
}

/** Keep the chat column mounted when a detail pane opens, preserving its draft. */
export function ResizableWorkspace({ primary, secondary, ratio, onRatioChange }: ResizableWorkspaceProps) {
  useI18n();
  const root = useRef<HTMLDivElement>(null);
  const handle = useRef<HTMLDivElement>(null);
  const drag = useRef<{ pointerId: number; x: number; ratio: number } | null>(null);
  const [width, setWidth] = useState(0);
  const [resizing, setResizing] = useState(false);
  const primaryId = useId();
  const hasSecondary = Boolean(secondary);
  const available = Math.max(1, width - HANDLE_WIDTH);
  // On small windows both columns can shrink, while normal desktop widths
  // leave room for the composer and the file/agent controls.
  const minimum = Math.min(0.35, 320 / available);
  const maximum = 1 - Math.min(0.35, 280 / available);
  const clamp = (value: number) => Math.min(maximum, Math.max(minimum, value));
  const effectiveRatio = clamp(Number.isFinite(ratio) ? ratio : 0.5);

  useLayoutEffect(() => {
    const element = root.current;
    if (!element) return;
    const observer = new ResizeObserver(() => setWidth(element.getBoundingClientRect().width));
    setWidth(element.getBoundingClientRect().width);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const finishDrag = useCallback(() => {
    const pointerId = drag.current?.pointerId;
    drag.current = null;
    setResizing(false);
    if (pointerId !== undefined && handle.current?.hasPointerCapture(pointerId)) {
      handle.current.releasePointerCapture(pointerId);
    }
  }, []);

  useEffect(() => {
    if (!hasSecondary) finishDrag();
    window.addEventListener('blur', finishDrag);
    return () => window.removeEventListener('blur', finishDrag);
  }, [hasSecondary, finishDrag]);

  return (
    <div ref={root} className="workspace-split" data-split={hasSecondary} data-resizing={resizing}
      style={{ gridTemplateColumns: hasSecondary ? `minmax(0, ${effectiveRatio}fr) ${HANDLE_WIDTH}px minmax(0, ${1 - effectiveRatio}fr)` : 'minmax(0, 1fr)' }}>
      <div id={primaryId} className="workspace-primary">{primary}</div>
      {hasSecondary && <>
        <div ref={handle} className="workspace-splitter" role="separator" tabIndex={0}
          aria-label={translateCurrent('ui.text.b5154511f008')} title={translateCurrent('ui.text.b5154511f008')}
          aria-orientation="vertical" aria-controls={primaryId}
          aria-valuemin={Math.round(minimum * 100)} aria-valuemax={Math.round(maximum * 100)} aria-valuenow={Math.round(effectiveRatio * 100)}
          onPointerDown={event => {
            if (event.button !== 0 || drag.current) return;
            event.preventDefault();
            event.currentTarget.focus();
            event.currentTarget.setPointerCapture(event.pointerId);
            drag.current = { pointerId: event.pointerId, x: event.clientX, ratio: effectiveRatio };
            setResizing(true);
          }}
          onPointerMove={event => {
            const start = drag.current;
            if (!start || start.pointerId !== event.pointerId) return;
            onRatioChange(clamp(start.ratio + (event.clientX - start.x) / available));
          }}
          onPointerUp={finishDrag} onPointerCancel={finishDrag} onLostPointerCapture={finishDrag}
          onDoubleClick={() => onRatioChange(clamp(0.5))}
          onKeyDown={event => {
            const step = event.shiftKey ? 0.1 : 0.02;
            const next = event.key === 'ArrowLeft' ? effectiveRatio - step : event.key === 'ArrowRight' ? effectiveRatio + step : event.key === 'Home' ? minimum : event.key === 'End' ? maximum : undefined;
            if (next === undefined) return;
            event.preventDefault();
            onRatioChange(clamp(next));
          }}><span aria-hidden="true" /></div>
        <div className="workspace-secondary">{secondary}</div>
        {resizing && <div className="workspace-resize-shield" aria-hidden="true" />}
      </>}
    </div>
  );
}
