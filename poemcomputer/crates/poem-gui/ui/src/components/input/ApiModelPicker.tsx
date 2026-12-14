import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { ReasoningEffortPanel, reasoningOptions } from './ReasoningEffortPicker';
import { useConfigStore } from '../../stores/useConfigStore';
import { Check, ChevronDown, Cpu, Search, Server, X } from 'lucide-react';

export interface ApiPickerProfile { id: string; name: string; provider: string; model: string; models: string[] }
interface Props { profiles: ApiPickerProfile[]; profileId?: string; model?: string; models: string[]; onProfile: (id: string) => void; onModel: (model: string) => void; disabled?: boolean; providerReadOnly?: boolean; allowCustomModel?: boolean; showReasoningEffort?: boolean }
export function ApiModelPicker({ profiles, profileId, model, models, onProfile, onModel, disabled = false, providerReadOnly = false, allowCustomModel = false, showReasoningEffort = true }: Props) {
  useLocaleRefresh();
  const [open, setOpen] = useState<'provider' | 'model' | null>(null);
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const [position, setPosition] = useState<{ left: number; width: number; maxHeight: number; top?: number; bottom?: number }>({ left: 8, bottom: 8, width: 340, maxHeight: 400 });
  const providerButton = useRef<HTMLButtonElement>(null);
  const modelButton = useRef<HTMLButtonElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const listId = useId();
  const effort = useConfigStore(state => state.config?.custom_reasoning_effort);
  const effortLabel = showReasoningEffort && effort ? reasoningOptions.find(item => item[0] === effort)?.[1] || effort : '';
  const selected = profiles.find(profile => profile.id === profileId);
  const options = useMemo(() => {
    const items = open === 'provider' ? profiles.map(profile => ({ id: profile.id, title: profile.name || profile.provider, description: translateCurrent("ui.text.4f1b935cfdf1", { p0: profile.provider, p1: new Set((profile.models?.length ? profile.models : [profile.model]).filter(Boolean)).size }) })) : models.map(value => ({ id: value, title: value, description: '' }));
    const value = query.trim().toLocaleLowerCase();
    const filtered = items.filter(item => `${item.title} ${item.description}`.toLocaleLowerCase().includes(value));
    const customModel = query.trim();
    if (allowCustomModel && open === 'model' && customModel && !models.includes(customModel)) {
      filtered.push({ id: customModel, title: translateCurrent('subagentTree.useCustomModel', { model: customModel }), description: '' });
    }
    return filtered;
  }, [open, profiles, models, selected, query, allowCustomModel]);
  const current = open === 'provider' ? profileId : model;
  const close = (restoreFocus = false) => {
    if (restoreFocus) (open === 'provider' ? providerButton : modelButton).current?.focus();
    setOpen(null);
  };
  const toggle = (kind: 'provider' | 'model') => {
    if (disabled) return;
    if (open === kind) { close(); return; }
    setQuery('');
    const index = kind === 'provider' ? profiles.findIndex(item => item.id === profileId) : models.indexOf(model || '');
    setActive(Math.max(0, index)); setOpen(kind);
  };
  const select = (id: string) => {
    if (disabled) return;
    if (open === 'provider') onProfile(id); else onModel(id);
    close(true);
  };
  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const anchor = (open === 'provider' ? providerButton : modelButton).current;
      if (!anchor) return;
      const rect = anchor.getBoundingClientRect();
      const width = Math.min(360, window.innerWidth - 16);
      const above = rect.top - 16, below = window.innerHeight - rect.bottom - 16;
      const height = Math.min(420, Math.max(120, above >= below ? above : below));
      setPosition({ left: Math.max(8, Math.min(rect.left, window.innerWidth - width - 8)), ...(above >= below ? { bottom: window.innerHeight - rect.top + 8 } : { top: rect.bottom + 8 }), width, maxHeight: height });
    };
    place(); search.current?.focus();
    window.addEventListener('resize', place); window.addEventListener('scroll', place, true);
    return () => { window.removeEventListener('resize', place); window.removeEventListener('scroll', place, true); };
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!popup.current?.contains(target) && !providerButton.current?.contains(target) && !modelButton.current?.contains(target)) setOpen(null);
    };
    document.addEventListener('pointerdown', outside);
    return () => document.removeEventListener('pointerdown', outside);
  }, [open]);
  useEffect(() => { if (open) popup.current?.querySelector(`[data-option-index="${active}"]`)?.scrollIntoView({ block: 'nearest' }); }, [active, open]);
  const index = Math.min(active, Math.max(0, options.length - 1));
  return <div className="api-model-picker flex min-w-0 items-center gap-1">
    <button type="button" ref={providerButton} disabled={disabled || providerReadOnly} onClick={() => toggle('provider')} aria-label={translateCurrent("ui.text.a0106ac4aa3d")} aria-haspopup={providerReadOnly ? undefined : 'listbox'} aria-expanded={providerReadOnly ? undefined : open === 'provider'} aria-controls={open === 'provider' ? listId : undefined} className="api-picker-trigger"><Server size={14} className="shrink-0" /><span className="truncate">{selected?.name || selected?.provider || translateCurrent("ui.text.033ed5945254")}</span>{!providerReadOnly && <ChevronDown size={12} className="shrink-0" />}</button>
    <span className="h-3 w-px bg-[var(--color-border)]" aria-hidden="true" />
    <button type="button" ref={modelButton} disabled={disabled || !selected || (!models.length && !allowCustomModel)} onClick={() => toggle('model')} aria-label={translateCurrent("ui.text.1afed6a81a25")} aria-haspopup="listbox" aria-expanded={open === 'model'} aria-controls={open === 'model' ? listId : undefined} className="api-picker-trigger api-picker-model"><Cpu size={14} className="shrink-0" /><span className="truncate" title={model}>{model || translateCurrent("ui.text.a999a1810ee7")}</span>{effortLabel && <span className="shrink-0 opacity-65">· {effortLabel}</span>}<ChevronDown size={12} className="shrink-0" /></button>
    {open && createPortal(<div ref={popup} className="api-picker-popup composer-popover glass-surface flex flex-col overflow-hidden rounded-xl p-1 shadow-dropdown" style={{ position: 'fixed', ...position, zIndex: 9040 }} onKeyDown={event => {
      if (event.key !== 'Escape' && (event.target as HTMLElement).closest?.('.effort-panel')) return;
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); close(true); }
      else if (event.key === 'Tab') close(true);
      else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
        event.preventDefault();
        setActive(event.key === 'Home' ? 0 : event.key === 'End' ? Math.max(0, options.length - 1) : Math.max(0, Math.min(options.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1))));
      } else if (event.key === 'Enter' && !event.nativeEvent.isComposing && event.keyCode !== 229 && options[index]) { event.preventDefault(); select(options[index].id); }
    }}>
      <div className="flex items-center justify-between px-3 py-2"><span className="text-xs font-medium">{open === 'provider' ? translateCurrent("ui.text.a0106ac4aa3d") : translateCurrent("ui.text.1afed6a81a25")}</span><button type="button" aria-label={translateCurrent("ui.text.24892502194e")} className="rounded p-1" onClick={() => close(true)}><X size={14} /></button></div>
      <div className="mx-2 mb-2 flex items-center gap-2 rounded-lg border border-[var(--color-border)] px-2 py-2"><Search size={14} className="shrink-0 opacity-60" /><input ref={search} role="combobox" aria-label={open === 'provider' ? translateCurrent("ui.text.f8738d96a005") : translateCurrent("ui.text.93a8734cce30")} aria-autocomplete="list" aria-expanded="true" aria-controls={listId} aria-activedescendant={options[index] ? `${listId}-${index}` : undefined} value={query} onChange={event => { setQuery(event.target.value); setActive(0); }} placeholder={open === 'provider' ? translateCurrent("ui.text.0fe4d93260b6") : translateCurrent("ui.text.8ec7b052f694")} className="min-w-0 flex-1 bg-transparent text-sm outline-none" /></div>
      <div id={listId} role="listbox" aria-label={open === 'provider' ? translateCurrent("ui.text.36eda6080216") : translateCurrent("ui.text.ea4bf042d1bc")} className="min-h-0 flex-1 overflow-y-auto">{options.map((item, optionIndex) => <button type="button" role="option" tabIndex={-1} id={`${listId}-${optionIndex}`} key={item.id} aria-selected={item.id === current} data-option-index={optionIndex} onPointerMove={() => setActive(optionIndex)} onClick={() => select(item.id)} className={`api-picker-option ${open === 'model' ? 'is-compact' : ''} ${index === optionIndex ? 'is-highlighted' : ''}`}>
        {open === 'provider' ? <Server size={16} className="mt-0.5 shrink-0" /> : <Cpu size={16} className="shrink-0" />}<div className="min-w-0 flex-1"><div className={`text-sm font-medium ${item.description ? 'break-words' : 'truncate'}`} title={item.title}>{item.title}</div>{item.description && <p className="mt-1 truncate text-xs opacity-65">{item.description}</p>}</div>{item.id === current && <Check size={16} className="mt-0.5 shrink-0 text-[var(--color-accent)]" />}
      </button>)}{!options.length && <p className="px-3 py-6 text-center text-sm opacity-65">{translateCurrent("ui.text.7b10b3966368")}{open === 'provider' ? translateCurrent("ui.text.033ed5945254") : translateCurrent("ui.text.c98e118e0a43")}</p>}</div>
      {open === 'model' && showReasoningEffort && <ReasoningEffortPanel />}
      <div className="border-t border-[var(--color-border)] px-3 py-2 text-xs opacity-60">{translateCurrent("ui.text.2b7ea5f48264")}</div>
    </div>, document.body)}
  </div>;
}
