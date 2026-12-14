import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useEffect, useId, useRef, useState, type ReactElement } from 'react';
import { createPortal } from 'react-dom';
import { CircleHelp, X } from 'lucide-react';
import { settingHelp } from './settingHelpContent';
import './settingsHelp.css';

interface Props {
  helpId: string;
  detailId?: string;
  title?: string;
  description?: string;
  choice?: boolean;
  inline?: boolean;
  children: ReactElement;
}

// Read labels only. Never read input values, selected options, or API keys.
function labelText(element: Element | null): string {
  if (!element) return '';
  const copy = element.cloneNode(true) as Element;
  copy.querySelectorAll('input,select,textarea,button,svg,[data-setting-help]').forEach(node => node.remove());
  return (copy.textContent || '').replace(/\s+/g, ' ').trim();
}

export function SettingsFieldHelp({ helpId, detailId, title, description, choice, inline: forceInline, children }: Props) {
  const { locale } = useLocaleRefresh();
  const [open, setOpen] = useState(false);
  const [heading, setHeading] = useState('');
  const trigger = useRef<HTMLButtonElement>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const headingId = useId();
  const bodyId = useId();
  const help = (detailId && settingHelp[detailId]) || settingHelp[helpId];
  const resolveTitle = () => {
    if (title) return title;
    if (detailId && settingHelp[detailId]) return help.title;
    if (choice && help) return help.title;
    const button = trigger.current;
    const control = button?.previousElementSibling as HTMLElement | null;
    const explicit = control?.getAttribute('aria-label');
    if (explicit) return explicit;
    const label = control instanceof HTMLInputElement || control instanceof HTMLSelectElement || control instanceof HTMLTextAreaElement
      ? Array.from(control.labels || []).map(labelText).find(Boolean) : undefined;
    if (label) return label;
    for (let parent = button?.parentElement, depth = 0; parent && depth < 4; parent = parent.parentElement, depth++) {
      const text = labelText(parent.querySelector('label,legend,h4,h3,strong,p'));
      if (text) return text.slice(0, 160);
    }
    return help?.title || translateCurrent("ui.text.35e32888ed11");
  };
  useEffect(() => {
    if (!open || !dialog.current) return;
    dialog.current.showModal();
    return () => { dialog.current?.close(); };
  }, [open]);
  useEffect(() => { if (open) setHeading(resolveTitle()); }, [locale, open, title, help]);
  const close = () => { dialog.current?.close(); setOpen(false); trigger.current?.focus(); };
  const button = <button ref={trigger} type="button" className="settings-help-button" data-setting-help={helpId} data-setting-help-detail={detailId}
    aria-label={translateCurrent("ui.text.6487581ee25f", { p0: title || help?.title || translateCurrent("ui.text.df3d58c7d84b") })} aria-haspopup="dialog" aria-expanded={open}
    title={translateCurrent("ui.text.3202669a8eef")} onMouseDown={event => event.stopPropagation()}
    onClick={event => { event.preventDefault(); event.stopPropagation(); setHeading(resolveTitle()); setOpen(true); }}>
    <CircleHelp size={15} aria-hidden="true" />
  </button>;
  if (children.type === 'button' && !title && !description) return children;
  const kind = children.type === 'input' ? (children.props as { type?: string }).type : undefined;
  const inline = forceInline || children.type === 'label' || kind === 'checkbox' || kind === 'radio';
  return <>
    {inline ? <>{children}{button}</> : <span className={choice ? 'settings-help-choice' : 'settings-help-field'}>{children}{button}</span>}
    {open && createPortal(<dialog ref={dialog} className="settings-help-dialog" aria-labelledby={headingId} aria-describedby={bodyId}
      onCancel={event => { event.preventDefault(); event.stopPropagation(); close(); }}
      onKeyDown={event => event.stopPropagation()}
      onClick={event => { event.stopPropagation(); if (event.target === event.currentTarget) close(); }}>
      <div className="settings-help-dialog-body">
        <div className="settings-help-heading"><h3 id={headingId}>{heading}</h3><button type="button" aria-label={translateCurrent("ui.text.60af20c75c8f")} onClick={close}><X size={18} /></button></div>
        <div id={bodyId} className="settings-help-copy">
          <p>{help?.text || translateCurrent("ui.text.46e582ea97c1")}</p>
          {description && <p>{description}</p>}
          {help?.tip && <p className="settings-help-tip">{help.tip}</p>}
        </div>
        <button type="button" className="settings-help-dismiss" onClick={close}>{translateCurrent("ui.text.de32e20193ad")}</button>
      </div>
    </dialog>, document.body)}
  </>;
}

/** Help for section headings and settings that do not render a form control. */
export function SettingsHelpIcon(props: Omit<Props, 'children' | 'choice' | 'inline'>) {
  useLocaleRefresh();
  return <SettingsFieldHelp {...props} title={props.title || settingHelp[props.helpId]?.title} inline><span hidden /></SettingsFieldHelp>;
}
