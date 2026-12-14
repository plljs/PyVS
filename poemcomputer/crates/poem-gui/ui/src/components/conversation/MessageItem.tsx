import { currentLocale } from '../../i18n';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { invoke } from '@tauri-apps/api/core';
import { useSessionStore, type Session } from '../../stores/useSessionStore';
import { writeClipboardText } from '../../services/clipboardService';
import { formatInvokeError } from '../../utils/errors';
import { explicitToolName, hasRecordedToolName as isSpecificToolName } from '../../utils/toolPresentation';
import { processElapsed } from '../../utils/processTiming';
import { ChatMediaGallery } from '../common/ChatMediaCard';
import { markdownMedia, toolMedia, uniqueMedia } from '../../utils/chatMedia';
import { usePanelStore } from '../../stores/usePanelStore';
import { PluginSlot } from '../plugins/PluginSlot';
import { pluginDisplayName, subscribeInstalledPlugins } from '../../plugins/registry';
import { User, Bot, Wrench, Clock, Copy, Check, ChevronRight, RotateCcw, Brain, GitBranch, Plug, TriangleAlert } from 'lucide-react';
import { memo, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { MarkdownContent, ANSWER_MD_COMPONENTS, THINKING_MD_COMPONENTS } from './MarkdownBlocks';
import { Message, ProcessItem, type ToolResult, useMessageStore } from '../../stores/useMessageStore';
import { CollapsibleContent, TodoListView } from './CollapsibleContent';
import { useI18n } from '../../i18n';
import { todoItemsFromUnknown } from '../../utils/todos';
import { toolValueRecords } from '../../utils/toolValues';
import { useUIStore } from '../../stores/useUIStore';
import { ToolCallGroup, groupProcessItems, type ProcessNote } from './ToolCallGroup';
import { EditedFilesCard } from './EditedFilesCard';
import { ThinkingIndicator } from './ThinkingIndicator';

interface MessageItemProps {
  message: Message;
  readOnly?: boolean;
  sessionId?: string;
}

/** Small label showing which plugin wrote a message, so it is never mistaken for the model. */
function PluginSourceBadge({ id }: { id: string }) {
  const name = useSyncExternalStore(subscribeInstalledPlugins, () => pluginDisplayName(id), () => id);
  return (
    <div className="mb-1 inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px]" title={id}
      style={{ background: 'color-mix(in srgb, var(--color-accent) 12%, transparent)', color: 'var(--color-accent)' }}>
      <Plug className="h-3 w-3" /> {translateCurrent('ui.pluginSource', { name })}
    </div>
  );
}

function MessageItemComponent({ message, readOnly = false, sessionId }: MessageItemProps) {
  useLocaleRefresh();
  const isUser = message.role === 'user';
  const isAssistant = message.role === 'assistant';
  const isTool = message.role === 'tool';
  const isPending = message.status === 'pending';
  const isActive = isAssistant && (isPending || message.status === 'streaming');
  const hasLiveDetails = Boolean(message.thinking?.trim()) || Boolean(message.tool_uses?.length || message.tool_use) || Boolean(message.process_items?.length);
  const mediaContent=useMemo(()=>markdownMedia(message.content || ''),[message.content]);
  const hasAssistantContent = Boolean(mediaContent.text.trim());
  const inferredMediaOwner=usePanelStore(state=>sessionId?undefined:state.panels.find(panel=>panel.messages.some(item=>item.id===message.id))?.sessionId)||undefined;
  const mediaOwner=sessionId||inferredMediaOwner;
  const [copied, setCopied] = useState(false);
  const [branching, setBranching] = useState(false);
  const [processCollapsed, setProcessCollapsed] = useState(false);
  const [contentExpandSignal, setContentExpandSignal] = useState<number | undefined>(undefined);
  const [toolExpandSignal, setToolExpandSignal] = useState<number | undefined>(undefined);
  const { t } = useI18n();
  const openRewindDialogFor = useUIStore((state) => state.openRewindDialogFor);
  const isQuerying = useMessageStore((state) => state.isQuerying);

  useEffect(() => {
    if (message.status === 'error') {
      setProcessCollapsed(false);
    } else if (message.status === 'pending' || message.status === 'streaming') {
      setProcessCollapsed(false);
    }
  }, [message.status]);

  useEffect(() => {
    const handleSearchNavigate = (event: Event) => {
      const detail = (event as CustomEvent<{
        messageId?: string;
        source?: string;
      }>).detail;
      if (!detail || detail.messageId !== message.id) return;

      if (detail.source === 'answer' || detail.source === 'question') {
        setContentExpandSignal((value) => (value ?? 0) + 1);
      }

      if (detail.source === 'thinking' || detail.source === 'tool_call' || detail.source === 'todo') {
        setProcessCollapsed(false);
        setToolExpandSignal((value) => (value ?? 0) + 1);
      }
    };

    window.addEventListener('poem-search-navigate', handleSearchNavigate);
    return () => window.removeEventListener('poem-search-navigate', handleSearchNavigate);
  }, [message.id]);

  const allTools = useMemo(() => {
  const allTools: ToolResult[] = [];
  const seenTools = new Map<string, number>();
  const addTool = (tool?: ToolResult) => {
    if (!tool) return;
    const normalizedTool = normalizeDisplayTool(tool);
    tool = normalizedTool;
    const key = tool.tool_use_id || `${tool.tool_name}:${JSON.stringify(tool.result)}`;
    const existingIndex = seenTools.get(key);
    if (existingIndex !== undefined) {
      allTools[existingIndex] = mergeDisplayTool(allTools[existingIndex], tool);
      return;
    }
    seenTools.set(key, allTools.length);
    allTools.push(tool);
  };
  message.process_items?.forEach(item => { if (item.type === 'tool') addTool(item.tool); });
  if (message.tool_uses && message.tool_uses.length > 0) {
    message.tool_uses.forEach(addTool);
  }
  addTool(message.tool_use);
  return allTools;
  }, [message.tool_uses, message.tool_use, message.process_items]);
  const mediaItems=useMemo(()=>uniqueMedia([...mediaContent.media,...toolMedia(message.content_blocks),...allTools.flatMap(tool=>toolMedia(tool.result)),...(message.process_items||[]).flatMap(item=>item.type==='tool'?toolMedia(item.tool.result):[])]),[mediaContent,allTools,message.content_blocks,message.process_items]);
  const processItems: ProcessItem[] = useMemo(() => mergeProcessItemsWithTools(
    message.process_items?.length
      ? message.process_items
      : [
          ...(message.thinking ? [{ type: 'text' as const, text: message.thinking }] : []),
        ],
    allTools,
  ), [message.process_items, message.thinking, allTools]);
  const processEntries = useMemo(() => groupProcessItems(processItems), [processItems]);
  const currentTool = isActive ? processItems.reduce<Extract<ProcessItem, { type: 'tool' }> | undefined>(
    (last, item) => item.type === 'tool' && item.tool.status === 'running' ? item : last, undefined,
  ) : undefined;
  const toolItemCount = useMemo(() => processItems.filter(item => item.type === 'tool').length, [processItems]);

  const handleCopy = async () => {
    try {
      await writeClipboardText(getPrimaryCopyText(message));
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (error) {
      useUIStore.getState().addToast({ type: 'error', message: formatInvokeError(error) });
    }
  };
  const handleBranch = async () => {
    if (!mediaOwner || branching || isQuerying) return;
    setBranching(true);
    try {
      const fork = await invoke<Session>('fork_chat_session', { sessionId: mediaOwner, messageId: message.id });
      await useSessionStore.getState().refreshSessions();
      await usePanelStore.getState().openSession(fork.id);
    } catch (error) {
      useUIStore.getState().addToast({ type: 'error', message: formatInvokeError(error) });
    } finally { setBranching(false); }
  };
  const timestamp = message.timestamp > 0 ? new Date(message.timestamp < 1e12 ? message.timestamp * 1000 : message.timestamp) : null;
  const validTimestamp = timestamp && !Number.isNaN(timestamp.getTime()) ? timestamp : null;
  const showFooter = !isPending && message.status !== 'streaming';

  return (
    <div className={`message-item group gap-3 py-3 ${isUser ? 'message-item-user' : 'grid grid-cols-[24px_minmax(0,1fr)]'}`} data-message-id={message.id} data-session-id={mediaOwner}>
      {!isUser && <div
        className="message-author flex h-9 items-center justify-center"
        style={{ color: 'var(--color-text-secondary)' }}
        title={isUser ? 'User' : isAssistant ? 'Assistant' : 'Tool'}
        aria-label={isUser ? 'User' : isAssistant ? 'Assistant' : 'Tool'}
      >
        {isUser && <User className="h-5 w-5" />}
        {isAssistant && <Bot className="h-5 w-5" />}
        {isTool && <Wrench className="h-5 w-5" />}
      </div>}

      <div className={`min-w-0 text-left ${isUser ? 'user-message-column' : ''}`}>
        {message.source && <PluginSourceBadge id={message.source} />}
        <div
          className="relative"
          style={{
            color: 'var(--color-text-primary)',
          }}
        >
          {hasLiveDetails && (
            <div
              className="process-activity"
              style={{
                backgroundColor: 'transparent',
                borderColor: 'color-mix(in srgb, var(--color-border) 70%, transparent)',
                color: 'var(--color-text-secondary)',
              }}
            >
              <button
                className="process-activity-heading"
                aria-expanded={!processCollapsed}
                aria-controls={`process-${message.id}`}
                onClick={() => {
                  setProcessCollapsed((value) => !value);
                }}
                type="button"
              >
                <ChevronRight className={`h-3.5 w-3.5 shrink-0 transition-transform ${processCollapsed ? '' : 'rotate-90'}`} />
                <Clock className="h-3.5 w-3.5 shrink-0 opacity-75" />
                <span className="min-w-0 flex-1 font-medium" style={{ color: 'var(--color-text-primary)' }}>
                  <ProcessTime message={message} />
                </span>
                {toolItemCount > 0 && (
                  <span className="shrink-0" style={{ color: 'var(--color-text-secondary)' }}>
                    {t('message.toolCount', { count: toolItemCount })}
                  </span>
                )}
              </button>

              {!processCollapsed && (
                <div id={`process-${message.id}`} className="process-activity-list" role="list" style={{ borderColor: 'color-mix(in srgb, var(--color-border) 68%, transparent)' }}>
                  {processEntries.map((item, idx) => (
                    item.type === 'tools' ? (
                      <ToolCallGroup key={`tools-${item.startIndex}`} items={item.items} currentTool={currentTool}
                        sessionId={mediaOwner} expandSignal={toolExpandSignal}
                        streaming={isActive}
                        active={isActive && (idx === processEntries.length - 1 || item.items.some(entry => entry.tool.status === 'running' || entry.tool.status === 'permission_requested'))} />
                    ) : renderProcessNote(item, idx)
                  ))}
                </div>
              )}
            </div>
          )}

          <div className="codex-markdown overflow-hidden text-[13px] leading-[1.64]">
            {isUser ? (
              <CollapsibleContent
                content={mediaContent.text}
                threshold={300}
                expandSignal={contentExpandSignal}
                render={(content) => (
                  <div
                    data-search-source="question"
                    className="user-message-bubble whitespace-pre-wrap rounded-md px-3 py-2 text-[13px] leading-[1.55]"
                    style={{
                      backgroundColor: 'var(--user-bubble-bg, #1c4279)',
                      color: 'var(--user-bubble-fg, #f5f8ff)',
                    }}
                  >
                    {content}
                  </div>
                )}
              />
            ) : isAssistant && !hasAssistantContent ? null : (
              <CollapsibleContent
                content={mediaContent.text}
                threshold={800}
                expandSignal={contentExpandSignal}
                render={(content) => (
                  <div data-search-source="answer">
                    <MarkdownContent text={content} components={ANSWER_MD_COMPONENTS} />
                  </div>
                )}
              />
            )}
          </div>

          {mediaItems.length>0 && <ChatMediaGallery items={mediaItems} sessionId={mediaOwner} />}


          {isAssistant && <EditedFilesCard tools={allTools} messageId={message.id} readOnly={readOnly} sessionId={mediaOwner} streaming={message.status === 'pending' || message.status === 'streaming'} />}

          {isActive && <ThinkingIndicator />}

          {showFooter && (
            <div className={`message-footer ${isUser ? 'message-footer-user' : ''}`}>
              {validTimestamp && <time dateTime={validTimestamp.toISOString()} title={validTimestamp.toLocaleString(currentLocale())}>{validTimestamp.toLocaleTimeString(currentLocale(), { hour: '2-digit', minute: '2-digit' })}</time>}
              {getPrimaryCopyText(message) && <button type="button" onClick={handleCopy} title={t('common.copy')} aria-label={t('common.copy')}>
                {copied ? <Check className="h-4 w-4" /> : <Copy className="h-4 w-4" />}
              </button>}
              {!readOnly && mediaOwner && (isUser || isAssistant) && <button type="button" onClick={handleBranch} disabled={branching || isQuerying} title={translateCurrent("ui.text.243ddde7d42d")} aria-label={translateCurrent("ui.text.243ddde7d42d")}>
                <GitBranch className="h-4 w-4" />
              </button>}
              {isUser && !readOnly && <button type="button" onClick={() => openRewindDialogFor(message.id)} disabled={isQuerying} title={t('gui.rewind.rollbackBefore')} aria-label={t('gui.rewind.rollbackBefore')}>
                <RotateCcw className="h-4 w-4" />
              </button>}
              {!readOnly && <PluginSlot name="message.actions" className="contents" context={{ sessionId: mediaOwner, messageId: message.id, role: message.role }} />}
            </div>
          )}

        </div>

        {/* Status */}
        {message.status === 'cancelled' && (
          <div className="text-xs mt-1" style={{ color: 'var(--color-text-secondary)' }}>
            {t('common.cancelled')}
          </div>
        )}
        {message.status === 'interrupted' && (
          <div className="text-xs mt-1" style={{ color: 'var(--color-warning)' }}>
            {t('message.interruptedResent')}
          </div>
        )}
      </div>
    </div>
  );
}

export const MessageItem = memo(MessageItemComponent);

function renderProcessNote(item: ProcessNote, index: number) {
  if (item.type === 'text') return item.text.trim() ? <ThinkingTextBlock key={`text-${index}`} text={item.text}/> : null;
  if (item.type === 'warning') return <div key={`warning-${index}`} role="listitem" className="process-activity-warning rounded-lg border px-3 py-2 text-xs"
    style={{ borderColor: 'color-mix(in srgb, var(--color-warning, #c78b32) 40%, transparent)',
      background: 'color-mix(in srgb, var(--color-warning, #c78b32) 8%, transparent)', color: 'var(--color-text-primary)' }}>
    <div role="status" className="flex items-start gap-2 whitespace-pre-wrap break-words [overflow-wrap:anywhere]">
      <TriangleAlert size={15} className="mt-0.5 shrink-0" style={{color: 'var(--color-warning, #c78b32)'}} aria-hidden="true"/>
      <span className="min-w-0">{item.text}</span>
    </div>
  </div>;
  return <div key={`error-${index}`} data-search-source="thinking" className="thinking-error-block process-activity-error" role="listitem"
    style={{ borderColor: 'color-mix(in srgb, var(--color-danger) 42%, transparent)',
      backgroundColor: 'color-mix(in srgb, var(--color-danger) 10%, transparent)', color: 'var(--color-danger)' }}>{item.text}</div>;
}

const ThinkingTextBlock = memo(function ThinkingTextBlock({ text }: { text: string }) {
  useLocaleRefresh();
  const todos = useMemo(() => todoItemsFromUnknown(text), [text]);
  const thinkingText = useMemo(() => normalizeThinkingText(text), [text]);
  if (todos?.length) {
    return (
      <div data-search-source="todo" className="thinking-text-block px-1 py-0.5">
        <TodoListView todos={todos} />
      </div>
    );
  }

  return (
    <div
      data-search-source="thinking"
      className="thinking-text-block process-activity-text" role="listitem"
      style={{
        color: 'var(--color-text-primary)',
      }}
    >
      <Brain className="process-text-icon" aria-hidden="true" /><div className="min-w-0 flex-1">
      <MarkdownContent text={thinkingText} components={THINKING_MD_COMPONENTS} /></div>
    </div>
  );
});

function normalizeThinkingText(text: string): string {
  const normalized = text.replace(/\r\n/g, '\n');
  const parts = normalized.split(/(```[\s\S]*?```)/g);

  return parts
    .map((part) => {
      if (part.startsWith('```')) {
        return part;
      }
      return part
        .split(/\n{2,}/)
        .map((paragraph) => {
          const trimmed = paragraph.trim();
          if (!trimmed) return '';
          if (isStructuredMarkdownBlock(trimmed)) {
            return paragraph;
          }
          return paragraph
            .split('\n')
            .map((line) => line.trim())
            .filter(Boolean)
            .join(' ');
        })
        .join('\n\n');
    })
    .join('');
}

function isStructuredMarkdownBlock(value: string): boolean {
  const lines = value.split('\n').map((line) => line.trim()).filter(Boolean);
  if (lines.length <= 1) return false;
  return lines.every((line) =>
    /^([-*+]|\d+\.)\s+/.test(line) ||
    /^#{1,6}\s+/.test(line) ||
    /^>\s?/.test(line) ||
    /^\|.*\|$/.test(line)
  );
}

function normalizeDisplayTool(tool: ToolResultLike): ToolResultLike {
  if (/computer\s*computer/i.test(tool.tool_name)) {
    return { ...tool, tool_name: 'Computer use' };
  }
  const actualName = explicitToolName(tool.tool_name, tool.input, tool.result);
  if (actualName) return { ...tool, tool_name: actualName };
  const parsedValues = [tool.result, tool.input].flatMap((value) => toolValueRecords(value));
  if (parsedValues.some((value) => typeof value.agentId === 'string' && typeof value.status === 'string')) {
    return { ...tool, tool_name: 'Agent' };
  }
  if (parsedValues.some((value) => 'retrieval_status' in value && 'task' in value)) {
    return { ...tool, tool_name: 'TaskOutput' };
  }
  if (parsedValues.some((value) => ['stdout', 'stderr', 'exitCode', 'durationMs'].some((key) => key in value))) {
    return { ...tool, tool_name: 'PowerShell' };
  }
  if (todoItemsFromUnknown(tool.result)?.length || todoItemsFromUnknown(tool.input)?.length) {
    return { ...tool, tool_name: 'TodoWrite' };
  }
  if (parsedValues.some((value) => 'pattern' in value && ('path' in value || 'output_mode' in value))) {
    return { ...tool, tool_name: 'Grep' };
  }
  if (parsedValues.some((value) => 'matches' in value || 'files' in value)) {
    return { ...tool, tool_name: 'Glob' };
  }
  return tool;
}

function mergeProcessItemsWithTools(items: ProcessItem[], tools: ToolResultLike[]): ProcessItem[] {
  const next = [...items];
  const indexById = new Map<string, number>();
  next.forEach((item, index) => {
    if (item.type === 'tool' && item.tool.tool_use_id) {
      indexById.set(item.tool.tool_use_id, index);
    }
  });
  for (const tool of tools) {
    const normalized = normalizeDisplayTool(tool);
    const index = normalized.tool_use_id ? indexById.get(normalized.tool_use_id) : undefined;
    if (index !== undefined) {
      const item = next[index];
      if (item.type === 'tool') {
        next[index] = { type: 'tool', tool: mergeDisplayTool(item.tool, normalized) };
      }
    } else {
      next.push({ type: 'tool', tool: normalized });
    }
  }
  return next;
}

function mergeDisplayTool(existing: ToolResultLike, incoming: ToolResultLike): ToolResultLike {
  return {
    ...existing,
    ...incoming,
    tool_name: isSpecificToolName(incoming.tool_name) ? incoming.tool_name : existing.tool_name,
    input: incoming.input ?? existing.input,
    result: isEmptyToolResult(incoming.result) ? existing.result : incoming.result,
    error: incoming.error || existing.error,
    progress: mergeProgress(existing.progress, incoming.progress),
  };
}

type ToolResultLike = ToolResult;

function mergeProgress(existing?: string[], incoming?: string[]): string[] | undefined {
  if (!existing?.length) return incoming;
  if (!incoming?.length) return existing;
  return [...existing, ...incoming];
}

function isEmptyToolResult(value: unknown): boolean {
  return value === undefined || value === null || (typeof value === 'string' && value.trim() === '');
}

function getPrimaryCopyText(message: Message): string {
  return (message.content || '').trim();
}

function ProcessTime({ message }: { message: Message }) {
  useLocaleRefresh();
  const mainLive = useMessageStore(state => state.isQuerying && state.messages.some(item => item.id === message.id));
  const panelLive = usePanelStore(state => state.panels.some(panel => panel.isQuerying && panel.messages.some(item => item.id === message.id)));
  const live = mainLive || panelLive;
  const active = live && (message.status === 'pending' || message.status === 'streaming');
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [active, message.id]);
  const elapsed = processElapsed(message, now, active);
  if (elapsed === null) return <>{active ? translateCurrent("ui.text.43ce458cae49") : translateCurrent("ui.text.a62acb184f47")}</>;
  const seconds = Math.floor(elapsed / 1000);
  const time = seconds >= 3600 ? translateCurrent("ui.text.6b8acb7e2be8", { p0: Math.floor(seconds / 3600), p1: Math.floor(seconds % 3600 / 60), p2: seconds % 60 }) : seconds >= 60 ? translateCurrent("ui.text.ce597b4b519e", { p0: Math.floor(seconds / 60), p1: seconds % 60 }) : translateCurrent("ui.text.e9dc5dd21306", { p0: seconds });
  return <>{active ? translateCurrent("ui.text.6f1417ecf89f") : translateCurrent("ui.text.cdc332b020c3")}{time}</>;
}
