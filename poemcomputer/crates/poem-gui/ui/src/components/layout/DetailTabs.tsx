import { useLayoutEffect, useRef } from 'react';
import { Bot, Diff, Globe, PanelRightClose, X } from 'lucide-react';
import { translateCurrent } from '../../i18n';
import { FileTypeIcon } from '../common/FileTypeIcon';

export interface DetailTab {
  id: string;
  kind: 'changes' | 'agent' | 'resource';
  title: string;
  path?: string;
  web?: boolean;
  onSelect: () => void;
  onClose: () => void;
}

export function DetailTabs({ tabs, activeId, onCloseAll }: { tabs: DetailTab[]; activeId: string; onCloseAll: () => void }) {
  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const list = root.current;
    const selected = list?.querySelector<HTMLElement>('[data-selected="true"]');
    if (!list || !selected) return;
    const reveal = () => {
      const bounds = list.getBoundingClientRect();
      const tabBounds = selected.getBoundingClientRect();
      if (tabBounds.left < bounds.left) list.scrollLeft -= bounds.left - tabBounds.left;
      else if (tabBounds.right > bounds.right) list.scrollLeft += tabBounds.right - bounds.right;
    };
    reveal();
    const observer = new ResizeObserver(reveal);
    observer.observe(list);
    return () => observer.disconnect();
  }, [activeId, tabs.length]);

  return <div className="workspace-pane-header review-tabs-bar">
    <div ref={root} className="review-tabs" role="tablist" aria-label={translateCurrent('ui.text.996b496eea2d')}
      onKeyDown={event => {
        if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key) || (event.target as HTMLElement).getAttribute('role') !== 'tab') return;
        const buttons = Array.from(root.current?.querySelectorAll<HTMLButtonElement>('[role="tab"]') || []);
        const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1 : (index + (event.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length;
        event.preventDefault();
        tabs[next]?.onSelect(); buttons[next]?.focus();
      }}>
      {tabs.map(tab => <div key={tab.id} className="review-tab" data-selected={activeId === tab.id} data-detail-kind={tab.kind} data-detail-resource={tab.kind === 'resource' ? tab.id : undefined}>
        <button type="button" role="tab" aria-selected={activeId === tab.id} tabIndex={activeId === tab.id ? 0 : -1} onClick={tab.onSelect} title={tab.path || tab.title}>
          {tab.kind === 'changes' ? <Diff size={17} /> : tab.kind === 'agent' ? <Bot size={17} /> : tab.web ? <Globe size={17} /> : <FileTypeIcon path={tab.path || tab.title} size={17} />}
          <span>{tab.title}</span>
        </button>
        <button type="button" className="review-tab-close" aria-label={translateCurrent('ui.text.780bce343cce', { p0: tab.title })} onClick={tab.onClose}><X size={14} /></button>
      </div>)}
    </div>
    <button type="button" className="review-icon-button review-close-pane" onClick={onCloseAll} aria-label={translateCurrent('changes.review.closeAll')} title={translateCurrent('changes.review.closeAll')}><PanelRightClose size={18} /></button>
  </div>;
}
