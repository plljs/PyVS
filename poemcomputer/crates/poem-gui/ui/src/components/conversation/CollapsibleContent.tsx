import { ToolActivityCard } from './ToolActivityCard';
import { subagentSelection } from '../../utils/subagentNavigation';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";

import { ToolImages } from './ToolImages';
import { EditDiffCard } from './EditDiffCard';
import { editPreview } from '../../utils/editPreview';


import { explicitToolName, toolDetails, toolDisplayLabel } from '../../utils/toolPresentation';
import { memo, useEffect, useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, Terminal, FileCode2, Search, Globe, Workflow, Wrench, Clock, MessageSquare, CalendarClock, Image } from 'lucide-react';
import { useI18n, translate } from '../../i18n';
import { useConfigStore } from '../../stores/useConfigStore';

import { normalizeDisplayPath } from '../../utils/pathDisplay';
import {
  normalizeTodoStatus,
  todoItemsFromToolUse,
  type TodoDisplayItem,
} from '../../utils/todos';
import { parseToolValue, toolValueRecords } from '../../utils/toolValues';
import './activity.css';

export type { TodoDisplayItem } from '../../utils/todos';

interface CollapsibleContentProps {
  content: string;
  threshold?: number;
  render: (content: string) => React.ReactNode;
  collapseSignal?: number;
  expandSignal?: number;
  collapsible?: boolean;
  title?: React.ReactNode;
}

/**
 * 可折叠内容组件。
 * 当内容长度超过 threshold 时默认折叠，显示前 threshold 个字符 + "展开"按钮。
 */
export function CollapsibleContent({ content, threshold = 500, render, collapseSignal, expandSignal, collapsible = false, title }: CollapsibleContentProps) {
  useLocaleRefresh();
  const [expanded, setExpanded] = useState(false);
  const { t } = useI18n();
  const shouldCollapse = collapsible || content.length > threshold;

  useEffect(() => {
    setExpanded(false);
  }, [collapseSignal]);

  useEffect(() => {
    if (expandSignal !== undefined) {
      setExpanded(true);
    }
  }, [expandSignal]);

  if (!shouldCollapse) {
    return <>{render(content)}</>;
  }

  return (
    <div>
      {title && (
        <button
          className="mt-3 flex w-full items-center gap-1.5 rounded-md border px-2 py-1.5 text-left text-xs transition-fast hover:bg-black/5 dark:hover:bg-white/5"
          style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-secondary)' }}
          onClick={() => setExpanded(!expanded)}
          type="button"
        >
          <ChevronRight className={`h-3 w-3 shrink-0 transition-transform ${expanded ? 'rotate-90' : ''}`} />
          {title}
        </button>
      )}
      {(!title || expanded) && render(expanded ? content : content.slice(0, threshold) + '\n\n...')}
      {!title && (
        <button
          onClick={() => setExpanded(!expanded)}
          className="mt-2 flex items-center gap-1 text-xs px-2 py-1 rounded-md transition-colors hover:bg-black/5 dark:hover:bg-white/5"
          style={{
            color: 'var(--color-accent)',
          }}
        >
          {expanded ? <ChevronDown className="w-3 h-3" /> : <ChevronRight className="w-3 h-3" />}
          {expanded ? t('tool.collapse') : t('tool.expandAll', { count: content.length })}
        </button>
      )}
    </div>
  );
}

interface CollapsibleToolResultProps {
  activeTitle?: boolean;
  sessionId?: string;
  toolName: string;
  result: unknown;
  isError?: boolean;
  error?: string;
  status?: 'running' | 'complete' | 'error' | 'cancelled' | 'permission_requested' | 'permission_resolved';
  input?: unknown;
  progress?: string[];
  images?: string[];
  collapseSignal?: number;
  expandSignal?: number;
}

/**
 * 工具调用结果折叠组件。默认折叠，点击展开查看完整结果。
 */
function CollapsibleToolResultComponent({ toolName, result, isError, error, status = 'complete', input, images, progress, collapseSignal, expandSignal, sessionId, activeTitle = false }: CollapsibleToolResultProps) {
  useLocaleRefresh();
  const [expanded, setExpanded] = useState(false);
  const displayName = displayToolName(toolName, input, result);
  const todoItems = todoItemsFromToolUse({ result, input, status });
  const isTodoTool = isTodoToolName(displayName) || Boolean(todoItems?.length);
  const isToolError = Boolean(isError || status === 'error');
  const animateTitle = activeTitle && status === 'running' && !isToolError;
  const diffPreview = useMemo(() => !isToolError && status === 'complete' ? editPreview(displayName, input, result) : null,
    [isToolError, status, displayName, input, result]);
  const selection = displayName.toLowerCase() === 'agent' ? subagentSelection(sessionId, input, result, status, error) : undefined;
  const openAgent = selection ? () => window.dispatchEvent(new CustomEvent('poemai:open-subagent', { detail: selection })) : undefined;
  const statusLabel = isToolError ? translateCurrent('ui.text.28384d7afd2e') : status === 'cancelled' ? translateCurrent('stream.queryCancelled') : status === 'running' ? translateCurrent('ui.text.1f0eb99b7ed0') : status === 'permission_requested' ? translateCurrent('ui.text.1e047f37e14f') : status === 'permission_resolved' ? translateCurrent('ui.text.4865a4baad75') : translateCurrent('ui.text.f28461bb49c8');
  useEffect(() => { if (collapseSignal !== undefined) setExpanded(false); }, [collapseSignal]);
  useEffect(() => { if (expandSignal !== undefined) setExpanded(true); }, [expandSignal]);
  if (diffPreview) return <EditDiffCard preview={diffPreview} toolName={displayName} collapseSignal={collapseSignal} expandSignal={expandSignal} />;
  return <div data-tool-name={displayName} data-search-source={isTodoTool ? 'todo' : 'tool_call'} className={`tool-result process-tool-row text-xs${expanded?' tool-activity-frame':''}`} role="listitem"
    style={{ color:'var(--color-text-secondary)' }}>
    <button className="process-tool-heading" type="button" onClick={() => setExpanded(value => !value)} aria-expanded={expanded}>
      <ActivityToolIcon name={displayName}/>
      <ToolTitle toolName={displayName} input={input} result={result} active={animateTitle}/>
      <span className="tool-status-badge ml-auto shrink-0" data-status={isToolError ? 'error' : status}>{statusLabel}</span>
      <ChevronRight className={'h-3.5 w-3.5 shrink-0 transition-transform ' + (expanded ? 'rotate-90' : '')} aria-hidden="true"/>
    </button>
    {images && images.length > 0 && <ToolImages images={images}/>}
    {expanded && <div className="tool-card-container" data-search-source={isTodoTool ? 'todo' : 'tool_call'}>
      <ToolActivityCard toolName={/^McpCall$/i.test(toolName)?toolName:displayName} input={input} result={result} status={status} isError={isToolError} error={error} progress={progress}
        todos={todoItems?.length ? <TodoListView todos={todoItems}/> : undefined} onOpenAgent={openAgent}/>
    </div>}
  </div>;
}

function ToolTitle({ toolName, input, result, active = false }: { toolName: string; input: unknown; result: unknown; active?: boolean }) {
  useLocaleRefresh();
  const displayName = displayToolName(toolName, input, result);
  const details = toolDetails(input, result);
  const title = [displayName, ...details.map(item => `${item.label}：${item.value}`)].join(' · ');
  return <span className="process-tool-description min-w-0 flex-1" title={title}>
    <span className={`process-tool-name${active ? ' activity-text-shimmer' : ''}`} title={displayName}>{displayName === 'unknown' ? translateCurrent("ui.text.99ad031e91ba") : toolDisplayLabel(displayName)}</span>
    {details.length > 0 && <span className="process-tool-metadata">
      {details.map(item => <span key={`${item.label}:${item.value}`} className="process-tool-parameter" title={`${item.label}：${item.value}`}>
        <span className="process-parameter-label">{item.label}</span>
        {item.kind === 'command' ? <code className="process-command">{item.value}</code> : <span className={item.kind === 'path' ? 'process-file-path' : undefined}>{item.value}</span>}
      </span>)}
    </span>}
  </span>;
}

function displayToolName(toolName: string, input: unknown, result: unknown): string {
  return explicitToolName(toolName, input, result) || inferToolName(input, result) || 'unknown';
}

function inferToolName(input: unknown, result: unknown): string | null {
  const values = [input, result].flatMap((value) => toolValueRecords(value));
  for (const value of values) {
    if (!value || typeof value !== 'object' || Array.isArray(value)) continue;
    const record = value as Record<string, unknown>;
    if (record.status === 'async_launched' && typeof record.agentId === 'string') return 'Agent';
    if (Array.isArray(record.todos) || Array.isArray(record.newTodos) || Array.isArray(record.oldTodos)) return 'TodoWrite';
    if (firstNonEmptyString(record.command, record.cmd, record.shell_command, record.script)) return inferShellToolName(record);
    if (readToolFilePath(record)) return 'Read';
    if (firstNonEmptyString(record.pattern, record.glob)) return 'Glob';
    if (firstNonEmptyString(record.regex, record.query)) return 'Grep';
  }
  return null;
}

function inferShellToolName(record: Record<string, unknown>): string {
  const command = firstNonEmptyString(record.command, record.cmd, record.shell_command, record.script)?.toLowerCase() || '';
  if (command.includes('powershell') || command.includes('pwsh') || command.includes('get-childitem') || command.includes('get-content')) return 'PowerShell';
  if (command.includes('cmd.exe') || command.includes('cmd /')) return 'cmd';
  // The protocol Shell tool uses the platform default shell.  On Windows
  // that is PowerShell; labelling every generic command as Bash is misleading
  // (and caused the UI to suggest Bash commands that cannot run in the host).
  return isWindowsHost() ? 'PowerShell' : 'Bash';
}

function isWindowsHost(): boolean {
  if (typeof navigator === 'undefined') return false;
  return /Windows/i.test(`${navigator.platform || ''} ${navigator.userAgent || ''}`);
}

function readToolFilePath(value: unknown): string | null {
  const parsed = typeof value === 'string' ? parseMaybeJson(value) : value;
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
  const record = parsed as Record<string, unknown>;
  const nestedFile = record.file;
  if (nestedFile && typeof nestedFile === 'object' && !Array.isArray(nestedFile)) {
    const fileRecord = nestedFile as Record<string, unknown>;
    const nestedPath = firstNonEmptyString(
      fileRecord.filePath,
      fileRecord.file_path,
      fileRecord.path,
      fileRecord.absolute_path,
      fileRecord.name,
    );
    if (nestedPath) return normalizeDisplayPath(nestedPath);
  }

  const path = firstNonEmptyString(
    record.filePath,
    record.file_path,
    record.path,
    record.absolute_path,
    record.fileName,
    record.filename,
  );
  return path ? normalizeDisplayPath(path) : null;
}

function firstNonEmptyString(...values: unknown[]): string | null {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return null;
}

function parseMaybeJson(value: string): unknown {
  return parseToolValue(value);
}

export const CollapsibleToolResult = memo(CollapsibleToolResultComponent);

export function TodoListView({ todos }: { todos: TodoDisplayItem[] }) {
  useLocaleRefresh();
  return (
    <div className="space-y-1.5">
      {todos.map((todo, index) => (
        <div
          key={`${todo.content}-${index}`}
          className="rounded-sm border px-2 py-1.5"
          style={{ borderColor: 'var(--color-border)', backgroundColor: 'var(--color-bg-main)' }}
        >
          <div className="flex min-w-0 items-center gap-2">
            <span
              className="h-1.5 w-1.5 shrink-0 rounded-full"
              style={{ backgroundColor: todoStatusColor(todo.status) }}
            />
            <span className="min-w-0 flex-1 truncate text-[13px] font-medium" style={{ color: 'var(--color-text-primary)' }}>
              {todo.content}
            </span>
            <span className="shrink-0 text-[11px]" style={{ color: todoStatusColor(todo.status) }}>
              {todoStatusLabel(todo.status)}
            </span>
          </div>
          {todo.activeForm && (
            <div className="mt-1 truncate pl-3.5 text-[12px]" style={{ color: 'var(--color-text-secondary)' }}>
              {todo.activeForm}
            </div>
          )}
        </div>
      ))}
    </div>
  );
}

function todoStatusLabel(status: string): string {
  const normalized = normalizeTodoStatus(status);
  if (normalized === 'completed') return translate(useConfigStore.getState().config?.language, 'structured.status.completed');
  if (normalized === 'in_progress') return translate(useConfigStore.getState().config?.language, 'structured.status.inProgress');
  return translate(useConfigStore.getState().config?.language, 'structured.status.pending');
}

function todoStatusColor(status: string): string {
  const normalized = normalizeTodoStatus(status);
  if (normalized === 'completed') return 'var(--color-success)';
  if (normalized === 'in_progress') return 'var(--color-accent)';
  return 'var(--color-text-tertiary)';
}

function isTodoToolName(toolName: string): boolean {
  const normalized = toolName.trim().toLowerCase().replace(/[\s_-]+/g, '');
  return normalized === 'todowrite' || normalized === 'todo';
}

function ActivityToolIcon({ name }: { name: string }) {
  useLocaleRefresh();
  const key = name.toLowerCase();
  const Icon = /currenttime|sleep/.test(key) ? Clock : /cron/.test(key) ? CalendarClock : /message|question/.test(key) ? MessageSquare : /image/.test(key) ? Image : /bash|shell|powershell|exec|cmd|terminal/.test(key) ? Terminal : /read|write|edit|file|patch/.test(key) ? FileCode2 : /search|grep|glob/.test(key) ? Search : /web|browser|fetch/.test(key) ? Globe : /agent|task|mcp/.test(key) ? Workflow : Wrench;
  return <Icon size={13} className="shrink-0 opacity-75" aria-hidden="true" />;
}
