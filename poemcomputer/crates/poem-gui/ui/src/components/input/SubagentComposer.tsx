import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { LoaderCircle, Send } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useConfigStore } from '../../stores/useConfigStore';
import { formatInvokeError } from '../../utils/errors';
import { ApiModelPicker, type ApiPickerProfile } from './ApiModelPicker';

interface Props {
  value: string;
  model?: string;
  profileId?: string | null;
  provider?: string | null;
  providerName?: string | null;
  disabled: boolean;
  pending: boolean;
  onChange: (value: string) => void;
  onApiChange: (choice: SubagentApiChoice) => void;
  onSend: () => void;
}

export interface SubagentApiChoice { model: string; profileId?: string }

/** Shares the main composer surface while keeping child model selection local. */
export function SubagentComposer({ value, model, profileId, provider, providerName, disabled, pending, onChange, onApiChange, onSend }: Props) {
  const { t } = useI18n();
  const config = useConfigStore(state => state.config);
  const [profiles, setProfiles] = useState<(ApiPickerProfile & { enabled: boolean; kind: string; base_url: string })[]>([]);
  const [profileError, setProfileError] = useState('');
  const textarea = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    let active = true;
    const refresh = () => void invoke<typeof profiles>('list_api_profiles')
      .then(items => { if (active) { setProfiles(items); setProfileError(''); } })
      .catch(error => { if (active) setProfileError(formatInvokeError(error)); });
    refresh();
    window.addEventListener('poem:api-profiles-updated', refresh);
    return () => { active = false; window.removeEventListener('poem:api-profiles-updated', refresh); };
  }, []);
  useLayoutEffect(() => {
    const area = textarea.current;
    if (!area) return;
    area.style.height = 'auto';
    area.style.height = `${Math.min(168, area.scrollHeight)}px`;
  }, [value]);
  const available = useMemo(() => profiles.filter(item => item.enabled && ['', 'text', 'both'].includes(item.kind || '')), [profiles]);
  const parentProfile = available.find(item => item.provider === config?.provider
    && item.base_url.replace(/\/$/, '') === config?.base_url?.replace(/\/$/, ''));
  const inheritedProfile: ApiPickerProfile = { id: '__parent__', name: t('subagentTree.inheritParent'), provider: config?.provider || '', model: config?.model || '', models: parentProfile?.models || [] };
  const selected = profileId ? available.find(item => item.id === profileId)
    || { id: profileId, name: providerName || provider || profileId, provider: provider || '', model: model || '', models: [] } : inheritedProfile;
  const currentModel = model ?? selected.model;
  const pickerProfiles = [inheritedProfile, ...available];
  if (profileId && !available.some(item => item.id === profileId)) pickerProfiles.push(selected);
  const models = Array.from(new Set([selected.model, ...selected.models, currentModel].filter(Boolean)));
  const selectProfile = (id: string) => {
    const profile = pickerProfiles.find(item => item.id === id);
    if (profile) onApiChange({ profileId: id === '__parent__' ? '' : id, model: profile.model || profile.models[0] || '' });
  };
  const canSubmit = !disabled && !pending && Boolean(value.trim());
  return <div className="composer-shell shrink-0">
    <div className="w-full px-5 pb-3 pt-2" style={{ containerType: 'inline-size', containerName: 'composer' }}>
      <div className="composer-card glass-surface relative flex min-h-[112px] flex-col gap-2 rounded-2xl px-4 py-3.5 transition-smooth" style={{ borderColor: 'transparent', boxShadow: 'var(--composer-shadow), inset 0 1px 3px rgba(0,0,0,.25)' }}>
        <div className="flex min-h-0 flex-1 flex-col gap-2">
          <textarea ref={textarea} disabled={disabled} value={value} onChange={event => onChange(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing && event.keyCode !== 229) { event.preventDefault(); if (canSubmit) onSend(); } }}
            rows={2} className="composer-textarea min-h-0 flex-1 resize-none overflow-y-auto px-1 py-0.5 text-[14px] leading-6 outline-none"
            style={{ backgroundColor: 'transparent', color: 'var(--color-text-primary)', maxHeight: 168 }}
            aria-label={t('ui.text.2e6b4d27da76')} placeholder={t('ui.text.2e6b4d27da76')} />
          <div className="composer-toolbar flex flex-wrap items-center gap-2">
            <ApiModelPicker profiles={pickerProfiles} profileId={selected.id} model={currentModel} models={models}
              onProfile={selectProfile} onModel={model => onApiChange({ profileId: profileId ?? undefined, model })} allowCustomModel showReasoningEffort={false} />
            <button type="button" onClick={onSend} disabled={!canSubmit}
              className="ml-auto flex h-9 items-center gap-1.5 rounded-lg px-3.5 text-[13px] font-semibold transition-fast active:scale-[0.98] disabled:cursor-not-allowed disabled:opacity-50"
              style={{ backgroundColor: canSubmit ? 'var(--color-text-primary)' : 'var(--color-bg-secondary)', color: canSubmit ? 'var(--color-bg-canvas)' : 'var(--color-text-secondary)' }}
              title={t('ui.text.871044bb0690')} aria-label={t('ui.text.871044bb0690')}>
              {pending ? <LoaderCircle className="h-4 w-4 animate-spin" /> : <Send className="h-4 w-4" />}<span className="composer-submit-label text-sm">{t('common.submit')}</span>
            </button>
          </div>
          <p className="px-1 text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>{t('subagentTree.apiSelectionHint')}</p>
          {profileError && <p role="status" className="text-xs" style={{ color: 'var(--color-warning)' }}>{profileError}</p>}
        </div>
      </div>
    </div>
  </div>;
}
