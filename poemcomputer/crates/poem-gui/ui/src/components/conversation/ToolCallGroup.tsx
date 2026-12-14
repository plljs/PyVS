import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { useEffect, useId, useState } from 'react';
import { ChevronRight, Terminal } from 'lucide-react';
import type { ProcessItem } from '../../stores/useMessageStore';
import { CollapsibleToolResult } from './CollapsibleContent';
import { useToolScrollFade } from '../../hooks/useToolScrollFade';

type ToolItem = Extract<ProcessItem, { type: 'tool' }>;
export type ProcessNote = Exclude<ProcessItem, ToolItem>;
type ToolGroupEntry = { type: 'tools'; items: ToolItem[]; startIndex: number };
export type ProcessEntry = ProcessNote | ToolGroupEntry;

/** Visible notes divide independently collapsible tool groups; whitespace and counts do not. */
export function groupProcessItems(items: ProcessItem[]): ProcessEntry[] {
  const entries: ProcessEntry[] = [];
  let group: ToolGroupEntry | undefined;
  for (const [index, item] of items.entries()) {
    if (item.type !== 'tool') {
      if (item.type === 'text' && !item.text.trim()) continue;
      entries.push(item);
      group = undefined;
      continue;
    }
    if (!group) {
      group = { type: 'tools', items: [], startIndex: index };
      entries.push(group);
    }
    group.items.push(item);
  }
  return entries;
}

export function ToolCallGroup({ items, active, streaming, currentTool, expandSignal, sessionId }: {
  items: ToolItem[]; currentTool?: ToolItem;
  active: boolean; streaming: boolean; expandSignal?: number; sessionId?: string;
}) {
  useLocaleRefresh();
  const [expanded, setExpanded] = useState(active);
  const id = useId();
  const scrollRef = useToolScrollFade(expanded);
  useEffect(() => { if (!streaming) setExpanded(false); }, [streaming]);
  useEffect(() => { if (expandSignal !== undefined) setExpanded(true); }, [expandSignal]);
  const failures = items.filter(({ tool }) => tool.status === 'error' || (!tool.success && (!tool.status || tool.status === 'complete'))).length;
  const hasCurrentTool = Boolean(currentTool && items.includes(currentTool));
  const itemLabel = translateCurrent("ui.text.49ccde43a154");
  const failureLabel = translateCurrent("ui.text.11301f0dc0cd");
  return <section className="process-tool-group" role="listitem" aria-label={translateCurrent("ui.text.b170a34e8902")}>
    <button type="button" className="process-tool-group-heading" aria-expanded={expanded} aria-controls={id} onClick={() => setExpanded(value => !value)}>
      <Terminal size={15} aria-hidden="true" /><span className={!expanded && hasCurrentTool ? 'activity-text-shimmer' : undefined}>{active ? translateCurrent("ui.text.88cdcd641ec2") : translateCurrent("ui.text.a8ca3c13eb75")} · {items.length} {itemLabel}</span>
      {failures > 0 && <span className="process-tool-group-errors">{failures} {failureLabel}</span>}
      <ChevronRight size={14} className={expanded ? 'rotate-90' : ''} aria-hidden="true" />
    </button>
    {expanded && <div ref={scrollRef} id={id} className="process-tool-group-list" role="list" tabIndex={0} aria-label={translateCurrent("ui.text.bfb481585786")}>
      {items.map((item, index) => <CollapsibleToolResult key={item.tool.tool_use_id || `${item.tool.tool_name}-${index}`}
        sessionId={sessionId} toolName={item.tool.tool_name} result={item.tool.result} input={item.tool.input} error={item.tool.error} status={item.tool.status} progress={item.tool.progress} images={item.tool.images} activeTitle={item === currentTool}
        isError={item.tool.status === 'error' || (!item.tool.success && (!item.tool.status || item.tool.status === 'complete'))} expandSignal={expandSignal} />)}
    </div>}
  </section>;
}
