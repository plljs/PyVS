import { formatInvokeError } from '../../utils/errors';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { SettingsFieldHelp } from './SettingsFieldHelp';
import { useRef, useState } from 'react';
import { appearanceDefaults, appearanceRegions, normalizeAppearance, type AppearanceRegion, type SurfaceStyle } from '../../utils/appearance';
import { useConfigStore } from '../../stores/useConfigStore';

export function SurfaceAppearanceSettings({ mode }: { mode: 'light' | 'dark' }) {
  useLocaleRefresh();
  const config = useConfigStore(state => state.config);
  const [region, setRegion] = useState<AppearanceRegion>('app');
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const settings = normalizeAppearance(config?.appearance);
  const surface = settings.surfaces[mode][region];
  const change = (patch: Partial<SurfaceStyle>, target = region, theme = mode) => {
    const current = normalizeAppearance(useConfigStore.getState().config?.appearance);
    useConfigStore.getState().updateConfig({ appearance: { ...current, surfaces: { ...current.surfaces, [theme]: { ...current.surfaces[theme], [target]: { ...current.surfaces[theme][target], ...patch } } } } });
  };
  const loadImage = async (file?: File) => {
    if (!file) return;
    const target = region, theme = mode;
    setError(''); setLoading(true);
    try {
      if (!['image/png', 'image/jpeg', 'image/webp'].includes(file.type)) throw new Error(translateCurrent("ui.text.c7c937043616"));
      if (file.size > 2 * 1024 * 1024) throw new Error(translateCurrent("ui.text.11832b0cc79d"));
      const data = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result));
        reader.onerror = () => reject(new Error(translateCurrent("ui.text.dd7b04512ced")));
        reader.readAsDataURL(file);
      });
      await new Promise<void>((resolve, reject) => {
        const image = new Image(); image.onload = () => resolve(); image.onerror = () => reject(new Error(translateCurrent("ui.text.12d0a77d0fb9"))); image.src = data;
      });
      change({ image: data }, target, theme);
    } catch (reason) { setError(formatInvokeError(reason)); }
    finally { setLoading(false); if (input.current) input.current.value = ''; }
  };
  return <section className="appearance-section surface-appearance-settings">
    <h3>{translateCurrent("ui.text.8c674ffd5d57")} {mode === 'dark' ? translateCurrent("ui.text.a6b75d068032") : translateCurrent("ui.text.aa0819dfc4d8")}</h3>
    <p className="text-xs opacity-70 mb-3">{translateCurrent("ui.text.8555ceceb972")}</p>
    <fieldset className="surface-region-picker"><legend>{translateCurrent("ui.text.11e3b97648a6")}</legend><div>{appearanceRegions.map(([key, label]) => <button key={key} type="button" aria-pressed={region === key} onClick={() => {setRegion(key);setError('');}}><span className={`surface-region-icon region-${key}`} aria-hidden="true"/>{label}</button>)}</div></fieldset>

    {region !== 'settings' && <><div className="appearance-row"><label htmlFor="surface-transparent">{translateCurrent('appearance.surface.transparent')}</label><input id="surface-transparent" type="checkbox" checked={surface.transparent} onChange={event => change({ transparent: event.target.checked })} /></div>
    <div className="appearance-row"><label htmlFor="surface-background-opacity">{translateCurrent('appearance.surface.backgroundOpacity')}</label><div className="flex items-center gap-2"><input id="surface-background-opacity" type="range" min="0" max="1" step=".01" disabled={!surface.transparent} value={surface.backgroundOpacity} onChange={event => change({ backgroundOpacity: Number(event.target.value) })} /><span className="text-xs">{Math.round((surface.transparent ? surface.backgroundOpacity : 1) * 100)}%</span></div></div>
    <p className="text-xs opacity-70">{translateCurrent('appearance.surface.transparencyHelp')}</p></>}
    <div className="appearance-row"><label htmlFor="surface-color">{translateCurrent("ui.text.bc0e09bf219c")}</label><div className="flex items-center gap-2"><SettingsFieldHelp helpId="SurfaceAppearanceSettings:3"><input id="surface-color" type="color" value={surface.color || (mode === 'dark' ? '#181818' : '#ffffff')} onChange={event => change({ color: event.target.value })} /></SettingsFieldHelp><span className="text-xs">{surface.color || translateCurrent("ui.text.70c4cd92fda1")}</span><button type="button" className="themed-btn-secondary rounded px-2 py-1" onClick={() => change({ color: '' })}>{translateCurrent("ui.text.6a0ae6668795")}</button></div></div>
    <div className="appearance-row"><span>{translateCurrent("ui.text.36887d9b2ad3")}</span><div className="flex flex-wrap items-center gap-2"><SettingsFieldHelp helpId="SurfaceAppearanceSettings:4"><input ref={input} className="hidden" type="file" accept="image/png,image/jpeg,image/webp" aria-label={translateCurrent("ui.text.b766cd7b42c8")} onChange={event => void loadImage(event.target.files?.[0])} /></SettingsFieldHelp><button type="button" disabled={loading} className="themed-btn-secondary rounded px-3 py-1" onClick={() => input.current?.click()}>{loading ? translateCurrent("ui.text.346ff60e6c7c") : surface.image ? translateCurrent("ui.text.4c5bfb10fc88") : translateCurrent("ui.text.9ad12a1ab4f6")}</button><button type="button" disabled={!surface.image || loading} className="themed-btn-secondary rounded px-3 py-1" onClick={() => change({ image: '' })}>{translateCurrent("ui.text.86d72aaba84d")}</button></div></div>
    {error && <p role="alert" className="text-sm" style={{ color: 'var(--color-danger)' }}>{error}</p>}
    {surface.image && <><div className="appearance-row"><label htmlFor="surface-image-opacity">{translateCurrent("ui.text.f8af2667c945")}</label><div className="flex items-center gap-2"><SettingsFieldHelp helpId="SurfaceAppearanceSettings:5"><input id="surface-image-opacity" type="range" min="0" max="1" step=".05" value={surface.imageOpacity} onChange={event => change({ imageOpacity: Number(event.target.value) })} /></SettingsFieldHelp><span className="text-xs">{Math.round(surface.imageOpacity * 100)}%</span></div></div><div className="appearance-row"><label htmlFor="surface-image-fit">{translateCurrent("ui.text.b663260f0816")}</label><SettingsFieldHelp helpId="SurfaceAppearanceSettings:6"><select id="surface-image-fit" className="themed-input rounded px-2 py-1" value={surface.fit} onChange={event => change({ fit: event.target.value })}><option value="cover">{translateCurrent("ui.text.3b0baf422478")}</option><option value="contain">{translateCurrent("ui.text.530aa0210369")}</option><option value="repeat">{translateCurrent("ui.text.01d70f8715e4")}</option></select></SettingsFieldHelp></div></>}
    {region !== 'settings' && <details className="settings-advanced"><summary>{translateCurrent('settings.redesign.surfaceAdvanced')}</summary><div className="settings-advanced-body">    {(['radius', 'blur'] as const).map(field => <div className="appearance-row" key={field}><label htmlFor={`surface-${field}`}>{field === 'radius' ? translateCurrent("ui.text.9c099ec034ea") : translateCurrent("ui.text.02d9949e845a")}</label><div className="flex items-center gap-2"><label className="flex items-center gap-1 text-xs"><SettingsFieldHelp helpId="SurfaceAppearanceSettings:1"><input type="checkbox" checked={surface[field] < 0} onChange={event => change({ [field]: event.target.checked ? -1 : field === 'radius' ? settings.radius : settings.blur })} /></SettingsFieldHelp>{translateCurrent("ui.text.9de2aae7a0e8")}</label><SettingsFieldHelp helpId="SurfaceAppearanceSettings:2"><input id={`surface-${field}`} className="themed-input w-20 rounded px-2 py-1" type="number" min="0" max={field === 'radius' ? 48 : 64} disabled={surface[field] < 0} value={surface[field] < 0 ? (field === 'radius' ? settings.radius : settings.blur) : surface[field]} onChange={event => { if (event.target.value !== '') change({ [field]: Number(event.target.value) }); }} /></SettingsFieldHelp></div></div>)}</div></details>}
    <div className="surface-background-preview" aria-label={translateCurrent("ui.text.9afb5c413b0b")} style={{ borderRadius: surface.radius < 0 ? settings.radius : surface.radius, backgroundColor: `color-mix(in srgb, ${surface.color || 'var(--color-bg-secondary)'} ${(surface.transparent ? surface.backgroundOpacity : 1) * 100}%, transparent)`, backgroundImage: surface.image ? `linear-gradient(color-mix(in srgb, ${surface.color || 'var(--color-bg-secondary)'} ${(1 - surface.imageOpacity) * 100}%, transparent), color-mix(in srgb, ${surface.color || 'var(--color-bg-secondary)'} ${(1 - surface.imageOpacity) * 100}%, transparent)), url("${surface.image}")` : undefined, backgroundSize: surface.fit === 'repeat' ? 'auto' : surface.fit, backgroundRepeat: surface.fit === 'repeat' ? 'repeat' : 'no-repeat' }}>{translateCurrent("ui.text.05c2d43b13be")}</div>
    <button type="button" className="themed-btn-secondary rounded px-3 py-1 mt-3" onClick={() => change(appearanceDefaults.surfaces[mode][region])}>{translateCurrent("ui.text.78904b247891")}</button>
  </section>;
}
