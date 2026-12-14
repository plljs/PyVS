import type { Message, ProcessItem, ToolResult } from '../stores/useMessageStore';
import { translate } from '../i18n';

export function serializeMessageForCopy(message: Message, language?: string): string {
  const parts: string[] = [];
  if (message.content?.trim()) {
    parts.push(message.content.trim());
  }

  const processItems = message.process_items?.length
    ? message.process_items
    : fallbackProcessItems(message);

  if (processItems.length > 0) {
    parts.push(
      [
        translate(language, 'serialization.thinking'),
        ...processItems.map((item) => serializeProcessItem(item, language)).filter(Boolean),
      ].join('\n\n')
    );
  }

  return parts.join('\n\n').trim();
}

export function serializeMessageProcessForCopy(message: Message, language?: string): string {
  const processItems = message.process_items?.length
    ? message.process_items
    : fallbackProcessItems(message);

  return processItems.map((item) => serializeProcessItem(item, language)).filter(Boolean).join('\n\n').trim();
}

function fallbackProcessItems(message: Message): ProcessItem[] {
  const items: ProcessItem[] = [];
  if (message.thinking?.trim()) {
    items.push({ type: 'text', text: message.thinking });
  }
  const tools = [...(message.tool_uses || [])];
  if (message.tool_use) {
    tools.push(message.tool_use);
  }
  const seen = new Set<string>();
  for (const tool of tools) {
    const key = tool.tool_use_id || `${tool.tool_name}:${JSON.stringify(tool.result)}`;
    if (seen.has(key)) continue;
    seen.add(key);
    items.push({ type: 'tool', tool });
  }
  return items;
}

function serializeProcessItem(item: ProcessItem, language?: string): string {
  if (item.type === 'text' || item.type === 'error' || item.type === 'warning') {
    return item.text.trim();
  }
  return serializeTool(item.tool, language);
}

function serializeTool(tool: ToolResult, language?: string): string {
  const lines = [`${tool.tool_name}${tool.status ? ` (${tool.status})` : ''}`];
  if (tool.input !== undefined && tool.input !== null) {
    lines.push(translate(language, 'serialization.input'));
    lines.push(formatUnknown(tool.input));
  }
  if (tool.progress?.length) {
    lines.push(translate(language, 'serialization.process'));
    lines.push(tool.progress.filter(Boolean).join('\n'));
  }
  if (tool.error) {
    lines.push(translate(language, 'serialization.error'));
    lines.push(tool.error);
  } else if (tool.result !== undefined && tool.result !== null && String(tool.result).trim() !== '') {
    lines.push(translate(language, 'serialization.result'));
    lines.push(formatUnknown(tool.result));
  }
  return lines.join('\n');
}

function formatUnknown(value: unknown): string {
  if (typeof value === 'string') return value;
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}
