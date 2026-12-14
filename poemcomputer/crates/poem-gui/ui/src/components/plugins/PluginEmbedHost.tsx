import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUIStore } from '../../stores/useUIStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { formatInvokeError } from '../../utils/errors';

/**
 * Shows a plugin-shipped native window (declared as `ui.embed.exe`) inside the page area.
 * The host process reparents that window into the main window; this component only reports
 * where it should sit. The folder is the current session's working directory.
 */
export function PluginEmbedHost({ pluginId, title }: { pluginId: string; title: string }) {
  const box = useRef<HTMLDivElement>(null);
  const [error, setError] = useState('');
  const [starting, setStarting] = useState(true);
  // A native child window always paints above HTML, so hide it while any overlay is open.
  const overlay = useUIStore(s => s.showSettings || !!s.pluginDialog);
  const folder = useSessionStore(s => s.currentSession?.working_directory) || useConfigStore(s => s.config?.working_directory) || null;

  const rect = () => {
    const el = box.current;
    if (!el) return null;
    const r = el.getBoundingClientRect();
    const scale = window.devicePixelRatio || 1;
    return { x: Math.round(r.left * scale), y: Math.round(r.top * scale), width: Math.round(r.width * scale), height: Math.round(r.height * scale) };
  };

  useEffect(() => {
    let active = true;
    setError('');
    setStarting(true);
    const start = rect();
    if (!start) return;
    invoke('plugin_embed_open', { pluginId, folder, rect: start })
      .then(() => { if (active) setStarting(false); })
      .catch(reason => { if (active) { setError(formatInvokeError(reason)); setStarting(false); } });
    return () => { active = false; void invoke('plugin_embed_hide', { pluginId }).catch(() => undefined); };
  }, [pluginId, folder]);

  useEffect(() => {
    const el = box.current;
    if (!el || starting || error) return;
    let frame = 0;
    let last = '';
    // Only talk to the host when the rectangle (or visibility) actually changed.
    const push = (force = false) => {
      const next = rect();
      if (!next) return;
      const key = `${next.x},${next.y},${next.width},${next.height},${overlay}`;
      if (!force && key === last) return;
      last = key;
      void invoke('plugin_embed_resize', { pluginId, rect: next, visible: !overlay }).catch(() => undefined);
    };
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => push());
    };
    push(true);
    const observer = new ResizeObserver(schedule);
    observer.observe(el);
    window.addEventListener('resize', schedule);
    // A sidebar collapsing moves the box without resizing it, which ResizeObserver cannot see.
    // The check is a cheap getBoundingClientRect compare, so a slow poll is a safe backstop.
    const poll = window.setInterval(schedule, 250);
    // Moving between monitors / changing system scale changes devicePixelRatio.
    const dpr = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    dpr.addEventListener('change', schedule);
    return () => {
      cancelAnimationFrame(frame);
      window.clearInterval(poll);
      observer.disconnect();
      dpr.removeEventListener('change', schedule);
      window.removeEventListener('resize', schedule);
    };
  }, [pluginId, overlay, starting, error]);

  return (
    <section className="flex min-h-0 flex-1 flex-col" data-plugin-embed={pluginId} aria-label={title}>
      <div ref={box} className="relative min-h-0 flex-1">
        {(starting || error) && (
          <div role={error ? 'alert' : 'status'} className="absolute inset-0 grid place-items-center p-6 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
            {error || `${title}…`}
          </div>
        )}
      </div>
    </section>
  );
}
