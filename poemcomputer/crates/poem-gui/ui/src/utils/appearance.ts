import { localizedLabels } from "../i18n";
export const appearanceRegions = localizedLabels([
  ['app', "ui.text.d8345fbd4847"], ['rail', "ui.text.a3b4092abf18"], ['sidebar', "ui.text.c980de330fcb"],
  ['chat', "ui.text.5bb19a84558d"], ['composer', "ui.text.1817f0f80020"], ['detail', "ui.text.2c31f768787a"],
  ['settings', 'settings.page.background'], ['dialog', "ui.text.0ca033cc5b0a"], ['card', "ui.text.339d9705eddb"], ['code', "ui.text.2c176e04746d"],
] as const);
export type AppearanceRegion = typeof appearanceRegions[number][0];
export interface SurfaceStyle { radius: number; blur: number; color: string; image: string; imageOpacity: number; fit: string; transparent: boolean; backgroundOpacity: number; }
const surfaceDefaults: SurfaceStyle = { radius: -1, blur: -1, color: '', image: '', imageOpacity: .25, fit: 'cover', transparent: false, backgroundOpacity: .82 };
function defaultSurfaces(): Record<AppearanceRegion, SurfaceStyle> {
  return Object.fromEntries(appearanceRegions.map(([key]) => [key, { ...surfaceDefaults, ...(['app', 'rail', 'sidebar', 'chat', 'detail', 'code'].includes(key) ? { blur: 0 } : {}), ...(['app', 'rail', 'sidebar', 'chat', 'detail'].includes(key) ? { radius: 0 } : {}) }])) as Record<AppearanceRegion, SurfaceStyle>;
}
export function validBackgroundImage(value: unknown): value is string {
  return typeof value === 'string' && value.length <= 2800000 && /^data:image\/(png|jpeg|webp);base64,[A-Za-z0-9+/]+={0,2}$/.test(value);
}
export const appearanceDefaults = {
  uiSize: 14, chatSize: 14, inputSize: 14, codeSize: 12, thinkingSize: 12,
  agentSize: 13, diffSize: 12, pathSize: 12, titleSize: 18, subtitleSize: 15,
  sessionSize: 13, sessionMetaSize: 11, sessionHeight: 48, sessionWeight: 500,
  railWidth: 56, railIconSize: 20, railLabelSize: 10, sidebarWidth: 264,
  lineHeight: 1.65, letterSpacing: 0, radius: 12, blur: 18, opacity: 0.82,
  duration: 180, panelDuration: 240, motionDistance: 10,
  uiFont: 'system', chatFont: 'inherit', codeFont: 'mono', sessionFont: 'inherit',
  motion: 'system', easing: 'smooth',
  surfaces: { light: defaultSurfaces(), dark: defaultSurfaces() },
  light: { accent: '', background: '', foreground: '', rail: '', railForeground: '', session: '' },
  dark: { accent: '', background: '', foreground: '', rail: '', railForeground: '', session: '' },
};
export type AppearanceSettings = typeof appearanceDefaults;
export const numericAppearanceFields = localizedLabels([
  ['uiSize', "ui.text.c8ba9db77f4c", 10, 24, 1], ['chatSize', "ui.text.4a8b08f487e6", 10, 32, 1],
  ['inputSize', "ui.text.319fda078cca", 10, 28, 1], ['codeSize', "ui.text.5797d78cf705", 9, 28, 1],
  ['thinkingSize', "ui.text.4f634a8b5bbe", 9, 24, 1], ['agentSize', "ui.text.2205bbd38bf7", 10, 28, 1],
  ['diffSize', "ui.text.65003af3dd58", 9, 28, 1], ['pathSize', "ui.text.7d37a727c9de", 9, 24, 1],
  ['titleSize', "ui.text.af0a6d6a7018", 14, 36, 1], ['subtitleSize', "ui.text.dcd4583bd75e", 11, 28, 1],
  ['sessionSize', "ui.text.5a638999c85b", 10, 24, 1], ['sessionMetaSize', "ui.text.aaa7648d3729", 9, 20, 1],
  ['sessionHeight', "ui.text.01b526ab44b0", 32, 100, 2], ['sessionWeight', "ui.text.0e8b8af42755", 300, 800, 100],
  ['railWidth', "ui.text.30c529da1b8b", 48, 112, 2], ['railIconSize', "ui.text.ca13822894e3", 16, 36, 1],
  ['railLabelSize', "ui.text.bf40bdaf7067", 9, 18, 1], ['sidebarWidth', "ui.text.4a7196fcf075", 220, 480, 4],
  ['lineHeight', "ui.text.909ec2b57ea2", 1.2, 2.4, 0.05], ['letterSpacing', "ui.text.c81aade16bf4", 0, 2, 0.1],
  ['radius', "ui.text.2532d64c5e32", 0, 28, 1], ['blur', "ui.text.41e0789d0d3a", 0, 48, 1],
  ['opacity', "ui.text.c2bc4da01964", 0.3, 1, 0.05], ['duration', "ui.text.5e93cc110476", 80, 800, 20],
  ['panelDuration', "ui.text.c3be8ab9bf68", 80, 1000, 20], ['motionDistance', "ui.text.12668c60edef", 0, 40, 1],
] as const);
const fonts: Record<string, string> = {
  yahei: '"Microsoft YaHei", sans-serif', cascadia: '"Cascadia Code", Consolas, monospace', simsun: '"SimSun", serif',
  system: '"Segoe UI", "Microsoft YaHei", sans-serif', sans: 'Arial, "Microsoft YaHei", sans-serif',
  serif: 'Georgia, "SimSun", serif', mono: 'Consolas, "Cascadia Code", monospace', inherit: 'var(--font-ui)',
};
export function normalizeAppearance(value?: Partial<AppearanceSettings> | null): AppearanceSettings {
  const result = { ...appearanceDefaults, light: { ...appearanceDefaults.light }, dark: { ...appearanceDefaults.dark }, surfaces: { light: defaultSurfaces(), dark: defaultSurfaces() } };
  if (!value || typeof value !== 'object') return result;
  for (const [key, , min, max] of numericAppearanceFields) {
    const number = value[key];
    if (typeof number === 'number' && Number.isFinite(number)) Object.assign(result, { [key]: Math.min(max, Math.max(min, number)) });
  }
  for (const key of ['uiFont', 'chatFont', 'codeFont', 'sessionFont'] as const) if (value[key] && value[key]! in fonts) result[key] = value[key]!;
  if (['system', 'reduced', 'full'].includes(value.motion || '')) result.motion = value.motion!;
  if (['smooth', 'spring', 'linear'].includes(value.easing || '')) result.easing = value.easing!;
  for (const mode of ['light', 'dark'] as const) for (const key of Object.keys(result[mode]) as Array<keyof typeof result.light>) {
    const color = value[mode]?.[key];
    if (typeof color === 'string' && /^#[0-9a-f]{6}$/i.test(color)) result[mode][key] = color;
  }
  for (const mode of ['light', 'dark'] as const) for (const [key] of appearanceRegions) {
    const source = value.surfaces?.[mode]?.[key];
    if (!source || typeof source !== 'object') continue;
    const target = result.surfaces[mode][key];
    for (const field of ['radius', 'blur'] as const) if (typeof source[field] === 'number' && Number.isFinite(source[field])) target[field] = Math.max(-1, Math.min(field === 'radius' ? 48 : 64, source[field]));
    if (typeof source.color === 'string' && /^#[0-9a-f]{6}$/i.test(source.color)) target.color = source.color;
    if (typeof source.transparent === 'boolean') target.transparent = source.transparent;
    if (typeof source.backgroundOpacity === 'number' && Number.isFinite(source.backgroundOpacity)) target.backgroundOpacity = Math.max(0, Math.min(1, source.backgroundOpacity));
    if (validBackgroundImage(source.image)) target.image = source.image;
    if (typeof source.imageOpacity === 'number' && Number.isFinite(source.imageOpacity)) target.imageOpacity = Math.max(0, Math.min(1, source.imageOpacity));
    if (['cover', 'contain', 'repeat'].includes(source.fit)) target.fit = source.fit;
  }
  return result;
}
export function applyAppearance(value?: Partial<AppearanceSettings> | null) {
  const settings = normalizeAppearance(value);
  const root = document.documentElement;
  for (const [key] of numericAppearanceFields) root.style.setProperty(`--appearance-${key}`, String(settings[key]) + (['lineHeight', 'opacity', 'sessionWeight'].includes(key) ? '' : ['duration', 'panelDuration'].includes(key) ? 'ms' : 'px'));
  for (const key of ['uiFont', 'chatFont', 'codeFont', 'sessionFont'] as const) root.style.setProperty(`--appearance-${key}`, fonts[settings[key]]);
  root.style.setProperty('--font-ui', fonts[settings.uiFont === 'inherit' ? 'system' : settings.uiFont]);
  root.style.setProperty('--font-mono', fonts[settings.codeFont === 'inherit' ? 'mono' : settings.codeFont]);
  root.style.setProperty('--glass-blur', `blur(${settings.blur}px) saturate(112%)`);
  root.style.setProperty('--glass-blur-strong', `blur(${settings.blur}px) saturate(120%)`);
  const reduced = settings.motion === 'reduced' || (settings.motion === 'system' && (window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false));
  root.dataset.motion = reduced ? 'reduced' : 'full';
  const easing = settings.easing === 'spring' ? 'cubic-bezier(.22,1,.36,1)' : settings.easing === 'linear' ? 'linear' : 'cubic-bezier(.2,.8,.2,1)';
  for (const key of ['smooth', 'spring', 'enter', 'exit']) root.style.setProperty(`--ease-${key}`, easing);
  for (const [key, factor] of [['fast', .55], ['normal', 1], ['slow', 1.4], ['dialog', 1]] as const) root.style.setProperty(`--duration-${key}`, `${reduced ? 0 : settings.duration * factor}ms`);
  root.style.setProperty('--duration-panel', `${reduced ? 0 : settings.panelDuration}ms`);
  const mode = root.dataset.theme === 'dark' ? 'dark' : 'light';
  applySurfaceAppearance(settings, mode);
  const palette = settings[mode];
  const mappings: Record<string, string> = { accent: '--color-accent', background: '--color-bg-main', foreground: '--color-text-primary', rail: '--appearance-rail-bg', railForeground: '--appearance-rail-fg', session: '--appearance-session-fg' };
  for (const [key, token] of Object.entries(mappings)) {
    const color = palette[key as keyof typeof palette];
    if (color) root.style.setProperty(token, color); else root.style.removeProperty(token);
  }
  for (const token of ['--bg-app-gradient', '--color-bg-canvas', '--color-bg-primary']) {
    if (palette.background) root.style.setProperty(token, palette.background); else root.style.removeProperty(token);
  }
  if (palette.accent) root.style.setProperty('--color-accent-hover', `color-mix(in srgb, ${palette.accent} 80%, ${palette.foreground || (mode === 'dark' ? '#ffffff' : '#000000')})`); else root.style.removeProperty('--color-accent-hover');
  for (const token of ['--code-fg', '--color-text-secondary']) {
    if (palette.foreground) root.style.setProperty(token, token === '--code-fg' ? palette.foreground : `color-mix(in srgb, ${palette.foreground} 72%, transparent)`); else root.style.removeProperty(token);
  }
}

// Region values live on the root so newly opened panels inherit the current preview.
export function applySurfaceAppearance(settings: AppearanceSettings, mode: 'light' | 'dark') {
  const root = document.documentElement;
  for (const [key] of appearanceRegions) {
    const surface = settings.surfaces[mode][key];
    const background = key === 'chat' && !surface.color && !surface.image ? settings.surfaces[mode].app : surface;
    const prefix = `--surface-${key}-`;
    if (key === 'settings') root.style.setProperty('--settings-image-opacity', String(surface.imageOpacity));
    root.toggleAttribute(`data-surface-${key}-image`, Boolean(background.image));
    root.style.setProperty(prefix + 'background-opacity', String(surface.transparent ? surface.backgroundOpacity : 1));
    root.style.setProperty(prefix + 'radius', surface.radius < 0 ? 'var(--appearance-radius)' : `${surface.radius}px`);
    root.style.setProperty(prefix + 'blur', `blur(${surface.blur < 0 ? settings.blur : surface.blur}px)`);
    if (surface.color) root.style.setProperty(prefix + 'color', surface.color); else root.style.removeProperty(prefix + 'color');
    root.style.setProperty(prefix + 'image', background.image ? `url("${background.image}")` : 'none');
    root.style.setProperty(prefix + 'overlay', `${(1 - background.imageOpacity) * 100}%`);
    const tint = `color-mix(in srgb, var(${prefix}color, var(--color-bg-secondary)) ${(1 - background.imageOpacity) * 100}%, transparent)`;
    root.style.setProperty(prefix + 'tint', background.image ? `linear-gradient(${tint}, ${tint})` : 'none');
    root.style.setProperty(prefix + 'size', background.fit === 'repeat' ? 'auto' : background.fit);
    root.style.setProperty(prefix + 'repeat', background.fit === 'repeat' ? 'repeat' : 'no-repeat');
  }
}
