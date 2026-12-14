export type ThemePreference = 'light' | 'dark' | 'system';

function systemPrefersDark(): boolean {
  return window.matchMedia?.('(prefers-color-scheme: dark)').matches ?? false;
}

export function resolveTheme(theme: string | undefined | null): 'light' | 'dark' {
  if (theme?.startsWith('dark')) return 'dark';
  if (theme?.startsWith('light')) return 'light';
  return systemPrefersDark() ? 'dark' : 'light';
}

export function applyTheme(theme: string | undefined | null) {
  const resolved = resolveTheme(theme);
  const html = document.documentElement;
  const update = () => {
    html.classList.toggle('dark', resolved === 'dark');
    html.dataset.theme = resolved;
    html.style.colorScheme = resolved;
  };

  // Commit immediately: queued ViewTransition callbacks can apply an obsolete
  // theme after a later color/size edit. CSS handles the visual transition.
  const previous = html.dataset.theme;
  update();
  if (previous && previous !== resolved && html.dataset.motion !== 'reduced') {
    html.classList.add('theme-transitioning');
    window.setTimeout(() => html.classList.remove('theme-transitioning'), 520);
  }
}
