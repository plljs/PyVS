import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { translateCurrent } from '../../i18n';
import { ChevronRight, Maximize2, MonitorPlay, X } from 'lucide-react';

interface ScreenshotData { mimeType: string; data: string }

const ALLOWED_MIME = /^image\/(png|jpe?g)$/i;
const MAX_CACHE = 40;
/** 引用（`插件id/文件名`）到 data URL 的缓存；同一张图在多处显示时只读一次。 */
const cache = new Map<string, Promise<string | null>>();

function loadScreenshot(reference: string): Promise<string | null> {
  const hit = cache.get(reference);
  if (hit) return hit;
  const slash = reference.indexOf('/');
  const pluginId = slash > 0 ? reference.slice(0, slash) : '';
  const file = slash > 0 ? reference.slice(slash + 1) : '';
  const promise = (pluginId && file
    ? invoke<ScreenshotData>('read_plugin_screenshot', { pluginId, file })
        .then((shot) => (ALLOWED_MIME.test(shot.mimeType) && /^[A-Za-z0-9+/=]+$/.test(shot.data)
          ? `data:${shot.mimeType};base64,${shot.data}` : null))
        .catch(() => null)
    : Promise.resolve(null));
  cache.set(reference, promise);
  // 失败（例如文件已被插件清理）不缓存，下次还能重试；同时限制缓存条数。
  promise.then((value) => { if (value === null) cache.delete(reference); });
  if (cache.size > MAX_CACHE) cache.delete(cache.keys().next().value as string);
  return promise;
}

function useScreenshot(reference: string | undefined): { src: string | null; state: 'loading' | 'ready' | 'missing' } {
  const [src, setSrc] = useState<string | null>(null);
  const [state, setState] = useState<'loading' | 'ready' | 'missing'>('loading');
  useEffect(() => {
    let cancelled = false;
    setSrc(null);
    if (!reference) { setState('missing'); return; }
    setState('loading');
    loadScreenshot(reference).then((value) => {
      if (cancelled) return;
      setSrc(value);
      setState(value ? 'ready' : 'missing');
    });
    return () => { cancelled = true; };
  }, [reference]);
  return { src, state };
}

/** 大图查看层：按 Esc 或点击背景关闭。 */
function ImageViewer({ src, title, onClose }: { src: string; title: string; onClose: () => void }) {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => { if (event.key === 'Escape') onClose(); };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);
  return <div role="dialog" aria-modal="true" aria-label={title} onClick={onClose}
    style={{ position: 'fixed', inset: 0, zIndex: 9999, background: 'rgba(0,0,0,0.78)', display: 'flex', alignItems: 'center', justifyContent: 'center', padding: 24 }}>
    <button type="button" aria-label={translateCurrent('screenshot.close')} onClick={onClose}
      style={{ position: 'absolute', top: 16, right: 16, color: '#fff', background: 'rgba(0,0,0,0.5)', border: 0, borderRadius: 6, padding: 6, cursor: 'pointer' }}>
      <X size={18} />
    </button>
    <img src={src} alt={title} onClick={(event) => event.stopPropagation()}
      style={{ maxWidth: '100%', maxHeight: '100%', objectFit: 'contain', borderRadius: 6, background: '#000' }} />
  </div>;
}

function Thumbnail({ reference, label, onOpen }: { reference: string; label: string; onOpen: (src: string) => void }) {
  const { src, state } = useScreenshot(reference);
  if (state === 'loading') {
    return <div style={{ width: 240, height: 140, border: '1px solid var(--color-border)', borderRadius: 6, opacity: 0.5, display: 'flex', alignItems: 'center', justifyContent: 'center' }}>…</div>;
  }
  if (!src) {
    return <div title={reference} style={{ width: 240, padding: 10, border: '1px dashed var(--color-border)', borderRadius: 6, opacity: 0.6, fontSize: 11 }}>
      {translateCurrent('screenshot.unavailable')}
    </div>;
  }
  return <button type="button" title={translateCurrent('screenshot.viewLarge')} onClick={() => onOpen(src)}
    style={{ position: 'relative', padding: 0, border: '1px solid var(--color-border)', borderRadius: 6, overflow: 'hidden', cursor: 'zoom-in', background: '#000', lineHeight: 0 }}>
    <img src={src} alt={label} style={{ display: 'block', maxWidth: 360, maxHeight: 220, objectFit: 'contain' }} />
    <span aria-hidden="true" style={{ position: 'absolute', right: 6, bottom: 6, background: 'rgba(0,0,0,0.55)', color: '#fff', borderRadius: 4, padding: 3, lineHeight: 0 }}>
      <Maximize2 size={12} />
    </span>
  </button>;
}

/**
 * 工具返回的截图（Computer Use 的虚拟桌面画面）。
 * 图像按引用从插件的 screenshots 目录读取，会话里只保存引用，所以历史会话也能显示。
 * 默认展开，可折叠；点击缩略图查看大图。
 */
export function ToolImages({ images, label }: { images: string[]; label?: string }) {
  const title = label ?? translateCurrent('screenshot.virtualDesktop');
  const [open, setOpen] = useState(true);
  const [viewer, setViewer] = useState<string | null>(null);
  if (images.length === 0) return null;
  return <div className="tool-images px-2 py-2" data-search-source="tool_call">
    <button type="button" className="tool-detail-label" aria-expanded={open} onClick={() => setOpen((value) => !value)}
      style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer', background: 'transparent', border: 0, padding: 0, color: 'inherit' }}>
      <MonitorPlay size={13} aria-hidden="true" />
      <span>{title} · {images.length}</span>
      <ChevronRight size={12} className={open ? 'rotate-90' : ''} aria-hidden="true" />
    </button>
    {open && <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginTop: 6 }}>
      {images.map((reference) => <Thumbnail key={reference} reference={reference} label={title} onOpen={setViewer} />)}
    </div>}
    {viewer && <ImageViewer src={viewer} title={title} onClose={() => setViewer(null)} />}
  </div>;
}
