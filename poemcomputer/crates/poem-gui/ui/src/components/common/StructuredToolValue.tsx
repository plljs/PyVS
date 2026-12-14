import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import { ChatMediaGallery } from './ChatMediaCard';
import { toolMedia, uniqueMedia } from '../../utils/chatMedia';
import { CodeBlock, inferCodeLanguage } from './CodeBlock';
import { normalizeDisplayPath } from '../../utils/pathDisplay';
import { useConfigStore } from '../../stores/useConfigStore';
import { translate } from '../../i18n';
import { parseToolValue, findAsyncAgentLaunch } from '../../utils/toolValues';

type StructuredToolValueProps = {
  value: unknown;
  className?: string;
  compact?: boolean;
  inlineParameters?: boolean;
};

type JsonRecord = Record<string, unknown>;

const FIELD_LABELS: Record<string, string> = {
  command: 'structured.command',
  cmd: 'structured.command',
  shell_command: 'structured.command',
  script: 'structured.script',
  description: 'structured.description',
  timeout: 'structured.timeout',
  timeout_ms: 'structured.timeout',
  run_in_background: 'structured.backgroundRun',
  dangerouslyDisableSandbox: 'structured.disableSandbox',
  file_path: 'structured.file',
  path: 'structured.path',
  old_string: 'structured.oldContent',
  new_string: 'structured.newContent',
  content: 'structured.content',
  pattern: 'structured.pattern',
  glob: 'structured.match',
  query: 'structured.query',
  regex: 'structured.regex',
  url: 'structured.url',
  uri: 'structured.url',
  todos: 'structured.tasks',
  activeForm: 'structured.activeDescription',
  status: 'structured.status',
  ruleContent: 'structured.rule',
  toolName: 'structured.tool',
  agentId: 'structured.agentId',
  task_id: 'structured.taskId',
  taskId: 'structured.taskId',
  outputFile: 'structured.outputFile',
  outputReadable: 'structured.outputReadable',
  canReadOutputFile: 'structured.outputReadable',
  prompt: 'structured.prompt',
  behavior: 'structured.behavior',
  message: 'structured.message',
  permission: 'structured.permission',
  destination: 'structured.destination',
  stdout: 'structured.output',
  stderr: 'structured.errorOutput',
};

const STATUS_LABELS: Record<string, string> = {
  pending: 'structured.status.pending',
  in_progress: 'structured.status.inProgress',
  completed: 'structured.status.completed',
  complete: 'structured.status.completed',
  error: 'structured.status.error',
  running: 'structured.status.running',
  async_launched: 'structured.status.running',
};

/** Returns true for the structured result emitted when an Agent was launched asynchronously. */
export function isAsyncAgentLaunchValue(value: unknown): boolean {
  const normalized = normalizeStructuredValue(value);
  return isRecord(normalized)
    && normalized.status === 'async_launched'
    && typeof normalized.agentId === 'string'
    && normalized.agentId.trim().length > 0;
}

export function StructuredToolValue({ value, className, compact = false, inlineParameters = false }: StructuredToolValueProps) {
  useLocaleRefresh();
  const normalized = normalizeStructuredValue(value);
  if (normalized === undefined || normalized === null || normalized === '') {
    return null;
  }

  if (inlineParameters) return <ToolParameterLine value={normalized} />;

  return (
    <div className={className || 'space-y-2'}>
      <StructuredNode value={normalized} compact={compact} />
    </div>
  );
}

function ToolParameterLine({ value }: { value: unknown }) {
  useLocaleRefresh();
  const language = useConfigStore.getState().config?.language;
  const entries: [string, unknown][] = isRecord(value) ? Object.entries(value).filter(([, item]) => item !== undefined) : [['value', value]];
  return <div className="tool-parameter-line" tabIndex={0} role="region" aria-label={translateCurrent("ui.text.0f78e5c48e51")}>
    {entries.map(([key, item]) => {
      const label = FIELD_LABELS[key] ? translate(language, FIELD_LABELS[key]) : key;
      let display = typeof item === 'string' ? item : JSON.stringify(item) ?? String(item);
      if (typeof item === 'string' && /(?:path|directory|cwd|workdir|filename|file_name)/i.test(key)) display = normalizeDisplayPath(item);
      return <span className="tool-parameter-entry" key={key} title={`${key}: ${display}`}>
        <span className="tool-parameter-key">{label}</span><span className="tool-parameter-equals">=</span>
        <code className="tool-parameter-value">{display === '' ? '""' : display}</code>
      </span>;
    })}
  </div>;
}

export function formatToolValuePlain(value: unknown): string {
  const normalized = normalizeStructuredValue(value);
  if (normalized === undefined || normalized === null) return '';
  if (isAsyncAgentLaunchValue(normalized)) {
    const record = normalized as JsonRecord;
    const agentId = firstString(record.agentId) || '';
    const description = firstString(record.description);
    const state = translate(useConfigStore.getState().config?.language, 'structured.status.running');
    return [translate(useConfigStore.getState().config?.language, 'structured.agent'), agentId, description, state]
      .filter(Boolean)
      .join(' · ');
  }
  const fileContent = extractFileContent(normalized);
  if (fileContent) return fileContent.content;
  const shellOutput = shellOutputText(normalized);
  if (shellOutput !== null) return shellOutput;
  if (typeof normalized === 'string') return normalized;
  try {
    return JSON.stringify(normalized, null, 2);
  } catch {
    return String(normalized);
  }
}

function StructuredNode({ value, compact = false }: { value: unknown; compact?: boolean }) {
  useLocaleRefresh();
  if (value === undefined || value === null) return null;
  if (isPrimitive(value)) {
    return compact ? <span>{formatPrimitive(value)}</span> : <PlainBlock>{formatPrimitive(value)}</PlainBlock>;
  }
  if (Array.isArray(value)) {
    return <ArrayView values={value} />;
  }
  if (isRecord(value)) {
    if (value.type === 'image' || value.type === 'image_url' || value.b64_json) {const images=uniqueMedia(toolMedia(value));if(images.length)return <ChatMediaGallery items={images}/>;}
    if (isAsyncAgentLaunchValue(value)) return <AsyncAgentLaunchView value={value} />;
    return <ObjectView value={value} />;
  }
  return <PlainBlock>{String(value)}</PlainBlock>;
}

function AsyncAgentLaunchView({ value }: { value: JsonRecord }) {
  useLocaleRefresh();
  const language = useConfigStore.getState().config?.language;
  const agentId = firstString(value.agentId);
  const description = firstString(value.description);
  const prompt = firstString(value.prompt);
  const outputFile = firstString(value.outputFile);
  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{translate(language, 'structured.agent')}</span>
        <span className="rounded px-1.5 py-0.5 text-[11px]" style={{ backgroundColor: 'rgba(59, 130, 246, 0.12)', color: 'var(--color-accent)' }}>
          {translate(language, 'structured.agentRunning')}
        </span>
      </div>
      {agentId && <FieldView name="agentId" value={agentId} emphasize />}
      {description && <FieldView name="description" value={description} />}
      {outputFile && <FieldView name="outputFile" value={normalizeDisplayPath(outputFile)} />}
      {typeof value.canReadOutputFile === 'boolean' && <FieldView name="outputReadable" value={value.canReadOutputFile} />}
      {prompt && <FieldView name="prompt" value={prompt} />}
    </div>
  );
}

function ObjectView({ value }: { value: JsonRecord }) {
  useLocaleRefresh();
  const fileContent = extractFileContent(value);
  if (fileContent) {
    return <FileContentView content={fileContent.content} path={fileContent.path} />;
  }

  const shellOutput = shellOutputText(value);
  if (shellOutput !== null) {
    return <ShellOutputView value={value} output={shellOutput} />;
  }

  if (Array.isArray(value.todos)) {
    return <TodosView todos={value.todos} />;
  }

  if (Array.isArray(value.rules) && value.type === 'addRules') {
    return <RulesUpdateView value={value} />;
  }

  if (hasCommandShape(value)) {
    return <CommandView value={value} />;
  }

  if (Array.isArray(value.edits)) {
    return <EditsView value={value} />;
  }

  const entries = Object.entries(value).filter(([, item]) => item !== undefined && item !== null && item !== '');
  if (entries.length === 0) return <PlainBlock>{translate(useConfigStore.getState().config?.language, 'structured.emptyObject')}</PlainBlock>;

  return (
    <div className="space-y-2">
      {entries.map(([key, item]) => (
        <FieldView key={key} name={key} value={item} />
      ))}
    </div>
  );
}

function FileContentView({ content, path }: { content: string; path?: string }) {
  useLocaleRefresh();
  const displayPath = path ? normalizeDisplayPath(path) : undefined;
  const language = inferCodeLanguage(content, displayPath);
  return (
    <div className="space-y-1.5">
      {displayPath && (
        <div className="truncate text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>
          {displayPath}
        </div>
      )}
      <CodeBlock code={content} language={language} compact maxHeight="min(52vh, 620px)" />
    </div>
  );
}

function ShellOutputView({ value, output }: { value: JsonRecord; output: string }) {
  useLocaleRefresh();
  const stderr = firstString(value.stderr);
  const exitCode = typeof value.exitCode === 'number' ? value.exitCode : undefined;
  const durationMs = typeof value.durationMs === 'number' ? value.durationMs : undefined;

  return (
    <div className="space-y-2">
      <FieldView name={output === stderr ? 'stderr' : 'stdout'} value={output || translate(useConfigStore.getState().config?.language, 'structured.noOutput')} code language={inferCodeLanguage(output)} />
      {(exitCode !== undefined || durationMs !== undefined) && (
        <div className="flex flex-wrap gap-2 text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>
          {exitCode !== undefined && <span>{translate(useConfigStore.getState().config?.language, 'structured.exitCode')} {exitCode}</span>}
          {durationMs !== undefined && <span>{durationMs} ms</span>}
        </div>
      )}
    </div>
  );
}

function CommandView({ value }: { value: JsonRecord }) {
  useLocaleRefresh();
  const description = firstString(value.description, value.reason);
  const command = firstString(value.command, value.cmd, value.shell_command, value.script);
  const rest = Object.entries(value).filter(
    ([key]) =>
      ![
        'description',
        'reason',
        'command',
        'cmd',
        'shell_command',
        'script',
        'timeout',
        'timeout_ms',
      ].includes(key)
  );
  const timeout = value.timeout ?? value.timeout_ms;

  return (
    <div className="space-y-2">
      {(description || timeout !== undefined) && (
        <div className="flex flex-wrap items-center gap-2">
          {description && (
            <div className="font-medium" style={{ color: 'var(--color-text-primary)' }}>
              {description}
            </div>
          )}
          {timeout !== undefined && timeout !== null && timeout !== '' && (
            <span
              className="rounded px-1.5 py-0.5 text-[11px] font-medium"
              style={{
                backgroundColor: 'rgba(59, 130, 246, 0.12)',
                color: 'var(--color-accent)',
                border: '1px solid rgba(59, 130, 246, 0.24)',
              }}
            >
              {translate(useConfigStore.getState().config?.language, 'structured.timeout')}: {formatTimeoutLabel(timeout)}
            </span>
          )}
        </div>
      )}
      {command && <FieldView name="command" value={command} code language={inferCommandLanguage(command)} />}
      {rest.map(([key, item]) => (
        <FieldView key={key} name={key} value={item} />
      ))}
    </div>
  );
}

function TodosView({ todos }: { todos: unknown[] }) {
  useLocaleRefresh();
  return (
    <div className="space-y-1.5">
      <div className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{translate(useConfigStore.getState().config?.language, 'structured.tasks')}</div>      {todos.map((item, index) => {
        if (!isRecord(item)) {
          return <PlainBlock key={index}>{formatPrimitive(item)}</PlainBlock>;
        }
        const content = firstString(item.content, item.activeForm) || translate(useConfigStore.getState().config?.language, 'structured.taskIndex', { index: index + 1 });
        const activeForm = firstString(item.activeForm);
        const status = firstString(item.status);
        return (
          <div key={index} className="rounded-sm px-2 py-1.5" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <div className="flex items-center gap-2">
              <span className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{content}</span>
              {status && (
                <span className="rounded px-1.5 py-0.5 text-[11px]" style={{ backgroundColor: 'var(--color-bg-canvas)', color: 'var(--color-text-secondary)' }}>
                  {STATUS_LABELS[status] || status}
                </span>
              )}
            </div>
            {activeForm && activeForm !== content && (
              <div className="mt-1" style={{ color: 'var(--color-text-secondary)' }}>{activeForm}</div>
            )}
          </div>
        );
      })}
    </div>
  );
}

function RulesUpdateView({ value }: { value: JsonRecord }) {
  useLocaleRefresh();
  const rules = Array.isArray(value.rules) ? value.rules : [];
  return (
    <div className="space-y-2">
      <FieldView name="behavior" value={value.behavior || 'allow'} />
      <FieldView name="destination" value={value.destination || translate(useConfigStore.getState().config?.language, 'structured.configDestination')} />
      <div className="space-y-1.5">
        <div className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{translate(useConfigStore.getState().config?.language, 'structured.rule')}</div>        {rules.map((rule, index) => (
          <div key={index} className="rounded-sm px-2 py-1.5" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <StructuredNode value={rule} />
          </div>
        ))}
      </div>
    </div>
  );
}

function EditsView({ value }: { value: JsonRecord }) {
  useLocaleRefresh();
  const edits = Array.isArray(value.edits) ? value.edits : [];
  const rest = Object.entries(value).filter(([key]) => key !== 'edits');
  return (
    <div className="space-y-2">
      {rest.map(([key, item]) => (
        <FieldView key={key} name={key} value={item} />
      ))}
      <div className="space-y-1.5">
        <div className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{translate(useConfigStore.getState().config?.language, 'structured.edits')}</div>        {edits.map((edit, index) => (
          <div key={index} className="rounded-sm px-2 py-1.5" style={{ backgroundColor: 'var(--color-bg-main)' }}>
            <StructuredNode value={edit} />
          </div>
        ))}
      </div>
    </div>
  );
}

function ArrayView({ values }: { values: unknown[] }) {
  useLocaleRefresh();
  if (values.length === 0) return <PlainBlock>{translate(useConfigStore.getState().config?.language, 'structured.emptyList')}</PlainBlock>;
  return (
    <div className="space-y-1.5">
      {values.map((item, index) => (
        <div key={index} className="rounded-sm px-2 py-1.5" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <StructuredNode value={item} />
        </div>
      ))}
    </div>
  );
}

function FieldView({ name, value, code, emphasize, language }: { name: string; value: unknown; code?: boolean; emphasize?: boolean; language?: string }) {
  useLocaleRefresh();
  if (value === undefined || value === null || value === '') return null;
  const label = translate(useConfigStore.getState().config?.language, FIELD_LABELS[name] || name);
  const displayValue = isPathFieldName(name) && typeof value === 'string' ? normalizeDisplayPath(value) : value;
  const translatedValues: Record<string, string> = { allow: 'structured.allow', deny: 'structured.deny', ask: 'structured.ask', resolved: 'structured.resolved' };
  const renderedValue = (name === 'behavior' || name === 'permission') && typeof displayValue === 'string' && translatedValues[displayValue]
    ? translate(useConfigStore.getState().config?.language, translatedValues[displayValue]) : displayValue;
  const primitive = isPrimitive(renderedValue);
  return (
    <div className="space-y-1">
      <div className="font-medium" style={{ color: 'var(--color-text-primary)' }}>{label}</div>
      {primitive ? (
        <PlainBlock code={code || typeof displayValue !== 'boolean'} emphasize={emphasize} language={language}>
          {formatPrimitive(renderedValue)}
        </PlainBlock>
      ) : (
        <div className="rounded-sm px-2 py-1.5" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <StructuredNode value={displayValue} />
        </div>
      )}
    </div>
  );
}

function isPathFieldName(name: string): boolean {
  return /^(?:filePath|file_path|path|absolute_path|fileName|filename|name)$/i.test(name);
}

function PlainBlock({ children, code, emphasize, language }: { children: React.ReactNode; code?: boolean; emphasize?: boolean; language?: string }) {
  useLocaleRefresh();
  const text = typeof children === 'string' ? children : String(children ?? '');
  if (code && (text.includes('\n') || Boolean(language && language !== 'text'))) {
    return <CodeBlock code={text} language={language} compact maxHeight="320px" />;
  }

  return (
    <div
      className={`whitespace-pre-wrap break-words rounded-sm px-2 py-1.5 ${code ? 'font-mono' : ''}`}
      style={{
        backgroundColor: 'var(--color-bg-main)',
        color: emphasize ? 'var(--color-text-primary)' : 'var(--color-text-secondary)',
      }}
    >
      {children}
    </div>
  );
}

function inferCommandLanguage(command: string): string {
  return inferCodeLanguage(command);
}

function normalizeStructuredValue(value: unknown): unknown {
  const parsed = parseToolValue(value);
  return findAsyncAgentLaunch(parsed) || parsed;
}

function extractFileContent(value: unknown): { content: string; path?: string } | null {
  if (!isRecord(value)) return null;

  const nestedFile = value.file;
  if (isRecord(nestedFile)) {
    const content = firstString(nestedFile.content, nestedFile.text, nestedFile.contents, nestedFile.data);
    if (content !== undefined) {
      return {
        content,
        path: firstString(
          nestedFile.filePath,
          nestedFile.path,
          nestedFile.file_path,
          nestedFile.absolute_path,
          nestedFile.fileName,
          nestedFile.filename,
          nestedFile.name,
          value.filePath,
          value.path,
          value.file_path,
          value.absolute_path,
          value.fileName,
          value.filename,
        ),
      };
    }
  }

  const hasFileIdentity = ['filePath', 'path', 'file_path', 'absolute_path', 'fileName', 'filename', 'name'].some(
    (key) => typeof value[key] === 'string' && String(value[key]).trim().length > 0
  );
  const hasReadShape = value.type === 'file'
    || value.kind === 'file'
    || value.tool === 'read'
    || value.toolName === 'Read'
    || value.tool_name === 'Read'
    || value.mime === 'text/plain'
    || value.media_type === 'text/plain';

  if (hasFileIdentity || hasReadShape) {
    const content = firstString(value.content, value.text, value.contents, value.data);
    if (content !== undefined) {
      return {
        content,
        path: firstString(value.filePath, value.path, value.file_path, value.absolute_path, value.fileName, value.filename, value.name),
      };
    }
  }

  return null;
}

function shellOutputText(value: unknown): string | null {
  if (!isRecord(value)) return null;
  const hasShellKeys = ['stdout', 'stderr', 'exitCode', 'durationMs', 'returnCodeInterpretation', 'isImage'].some(
    (key) => key in value
  );
  if (!hasShellKeys) return null;
  const stdout = firstString(value.stdout);
  if (stdout !== undefined) return stdout;
  const stderr = firstString(value.stderr);
  if (stderr !== undefined) return stderr;
  return '';
}

function hasCommandShape(value: JsonRecord): boolean {
  return ['command', 'cmd', 'shell_command', 'script'].some((key) => typeof value[key] === 'string');
}

function isRecord(value: unknown): value is JsonRecord {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isPrimitive(value: unknown): value is string | number | boolean {
  return ['string', 'number', 'boolean'].includes(typeof value);
}

function firstString(...values: unknown[]): string | undefined {
  return values.find((value): value is string => typeof value === 'string' && value.trim().length > 0)?.trim();
}

function formatPrimitive(value: unknown): string {
  if (typeof value === 'boolean') {
    return value
      ? translate(useConfigStore.getState().config?.language, 'common.yes')
      : translate(useConfigStore.getState().config?.language, 'common.no');
  }
  if (typeof value === 'number') return String(value);
  if (typeof value === 'string') return value;
  return String(value);
}

function formatTimeoutLabel(value: unknown): string {
  if (typeof value === 'number') {
    if (value >= 1000 && value % 1000 === 0) return `${value / 1000}s`;
    if (value >= 1000) return `${(value / 1000).toFixed(1)}s`;
    return `${value}ms`;
  }
  const numeric = typeof value === 'string' ? Number(value) : Number.NaN;
  if (Number.isFinite(numeric)) return formatTimeoutLabel(numeric);
  return String(value);
}
