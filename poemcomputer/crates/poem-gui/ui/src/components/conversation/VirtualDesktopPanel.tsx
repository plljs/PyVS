import { memo, useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, MonitorPlay } from 'lucide-react';
import type { Message } from '../../stores/useMessageStore';
import { ToolImages } from './ToolImages';
import { translateCurrent, useI18n } from '../../i18n';

/** 本会话里最近的截图引用（最新的在最后），最多 `limit` 张。 */
export function latestScreenshotReferences(messages: Message[], limit: number): string[] {
  const found: string[] = [];
  for (let m = messages.length - 1; m >= 0 && found.length < limit; m -= 1) {
    const tools = messages[m].tool_uses || [];
    for (let t = tools.length - 1; t >= 0 && found.length < limit; t -= 1) {
      const images = tools[t].images || [];
      for (let i = images.length - 1; i >= 0 && found.length < limit; i -= 1) found.push(images[i]);
    }
  }
  return found.reverse();
}

/**
 * 虚拟桌面实时面板：悬浮在对话右上角，始终显示 Computer Use 的最新画面。
 * 没有截图时不显示；可折叠成一个小标签。
 */
export const VirtualDesktopPanel = memo(function VirtualDesktopPanel({ messages }: { messages: Message[] }) {
  useI18n();
  const [collapsed, setCollapsed] = useState(false);
  const latest = useMemo(() => latestScreenshotReferences(messages, 1), [messages]);
  if (latest.length === 0) return null;
  return <div className="virtual-desktop-panel" role="complementary" aria-label={translateCurrent('screenshot.virtualDesktop')}
    style={{ position: 'absolute', top: 8, right: 16, zIndex: 15, maxWidth: 380, borderRadius: 8, border: '1px solid var(--color-border)', background: 'var(--color-bg-secondary)', boxShadow: '0 4px 16px rgba(0,0,0,0.18)' }}>
    <button type="button" aria-expanded={!collapsed} onClick={() => setCollapsed((value) => !value)}
      style={{ display: 'flex', width: '100%', alignItems: 'center', gap: 6, padding: '6px 10px', background: 'transparent', border: 0, cursor: 'pointer', color: 'var(--color-text-secondary)', fontSize: 12 }}>
      <MonitorPlay size={14} aria-hidden="true" />
      <span style={{ flex: 1, textAlign: 'left' }}>{translateCurrent('screenshot.virtualDesktopLive')}</span>
      {collapsed ? <ChevronRight size={14} aria-hidden="true" /> : <ChevronDown size={14} aria-hidden="true" />}
    </button>
    {!collapsed && <ToolImages images={latest} label={translateCurrent('screenshot.currentFrame')} />}
  </div>;
});
