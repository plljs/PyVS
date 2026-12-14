/** 来自实时事件和持久化的工具输入/结果值的统一标准化处理。 */
export type ToolRecord = Record<string, unknown>;

/** Locate a typed result through JSON strings and transport envelopes. */
export function structuredToolResult(value: unknown, fields: string[], depth = 0): ToolRecord | null {
  if (depth > 8) return null;
  const parsed = parseToolValue(value);
  if (parsed !== value) return structuredToolResult(parsed, fields, depth + 1);
  if (Array.isArray(parsed)) {
    for (const item of parsed) {
      const result = structuredToolResult(item, fields, depth + 1);
      if (result) return result;
    }
  } else if (parsed && typeof parsed === 'object') {
    const object = parsed as ToolRecord;
    if (fields.some(field => field in object)) return object;
    for (const key of ['result', 'output', 'data', 'content', 'text', 'structuredContent', 'tool_result', 'toolResult']) {
      if (object[key] === undefined) continue;
      const result = structuredToolResult(object[key], fields, depth + 1);
      if (result) return result;
    }
  }
  return null;
}

export function shellExecutionResult(value: unknown, depth = 0): ToolRecord | null {
  if (depth > 8) return null;
  const parsed = parseToolValue(value);
  if (parsed !== value) return shellExecutionResult(parsed, depth + 1);
  if (Array.isArray(parsed)) {
    for (const item of parsed) {
      const result = shellExecutionResult(item, depth + 1);
      if (result) return result;
    }
  } else if (parsed && typeof parsed === 'object') {
    const object = parsed as ToolRecord;
    if ('stdout' in object || 'stderr' in object || 'exitCode' in object || 'exit_code' in object) return object;
    for (const key of ['result', 'output', 'data', 'content', 'text', 'tool_result', 'toolResult']) {
      if (object[key] === undefined) continue;
      const result = shellExecutionResult(object[key], depth + 1);
      if (result) return result;
    }
  }
  return null;
}

/** Unwrap the transport, but never parse or rewrite the file's own contents. */
export function readFileResult(value: unknown, depth = 0): ToolRecord | null {
  if (depth > 8) return null;
  const parsed = parseToolValue(value);
  if (parsed !== value) return readFileResult(parsed, depth + 1);
  if (Array.isArray(parsed)) {
    for (const item of parsed) {
      const result = readFileResult(item, depth + 1);
      if (result) return result;
    }
  } else if (parsed && typeof parsed === 'object') {
    const object = parsed as ToolRecord;
    const file = object.file && typeof object.file === 'object' ? object.file as ToolRecord : object;
    if (typeof file.content === 'string' && (object.file !== undefined || object.type === 'text' ||
        ['filePath', 'file_path', 'path', 'startLine', 'numLines'].some(key => key in file))) return object;
    if (Array.isArray(file.cells) || object.type === 'image' || object.type === 'image_url') return object;
    for (const key of ['result', 'output', 'data', 'content', 'text', 'tool_result', 'toolResult']) {
      if (object[key] === undefined) continue;
      const result = readFileResult(object[key], depth + 1);
      if (result) return result;
    }
  }
  return null;
}

/** Glob results can be JSON text, double-encoded text, or tool envelopes. */
export function globFileList(value: unknown, depth = 0): string[] | null {
  if (depth > 6) return null;
  const parsed = parseToolValue(value);
  if (parsed !== value) return globFileList(parsed, depth + 1);
  if (Array.isArray(parsed)) {
    if (parsed.every(item => typeof item === 'string')) return parsed;
    for (const item of parsed) {
      const files = globFileList(item, depth + 1);
      if (files !== null) return files;
    }
  } else if (parsed && typeof parsed === 'object') {
    const object = parsed as ToolRecord;
    for (const key of ['filenames', 'files']) {
      if (Array.isArray(object[key]) && (object[key] as unknown[]).every(item => typeof item === 'string')) {
        return object[key] as string[];
      }
    }
    for (const key of ['result', 'output', 'data', 'content', 'text', 'tool_result', 'toolResult']) {
      if (object[key] === undefined) continue;
      const files = globFileList(object[key], depth + 1);
      if (files !== null) return files;
    }
  }
  return null;
}

// 渲染路径会对同一个工具结果字符串反复解析（每个流式 token 一次）。
// 按字符串内容做小型 LRU 缓存；调用方只读解析结果。
const PARSE_CACHE_LIMIT = 256;
const PARSE_CACHE_MIN_LENGTH = 2;
const parseCache = new Map<string, unknown>();

export function parseToolValue(value: unknown): unknown {
  if (typeof value !== 'string') return value;
  if (value.length < PARSE_CACHE_MIN_LENGTH) return parseToolValueUncached(value);
  if (parseCache.has(value)) {
    const hit = parseCache.get(value);
    parseCache.delete(value);
    parseCache.set(value, hit);
    return hit;
  }
  const result = parseToolValueUncached(value);
  parseCache.set(value, result);
  if (parseCache.size > PARSE_CACHE_LIMIT) {
    const oldest = parseCache.keys().next().value;
    if (oldest !== undefined) parseCache.delete(oldest);
  }
  return result;
}

function parseToolValueUncached(value: string): unknown {
  let text = value.trim();
  if (!text) return value;

  // 有时 provider 会在 JSON 前添加 `JSON` 前缀或用 markdown 围栏包裹。
  text = text.replace(/^```(?:json)?\s*/i, '').replace(/\s*```$/i, '').trim();
  text = text.replace(/^JSON\s*/i, '').trim();
  try {
    return JSON.parse(text);
  } catch {
    // 可能有简短的说明前缀在有效的 JSON 对象之前。
    const firstObject = text.indexOf('{');
    const lastObject = text.lastIndexOf('}');
    if (firstObject >= 0 && lastObject > firstObject) {
      try {
        return JSON.parse(text.slice(firstObject, lastObject + 1));
      } catch {
        // 当不是有效的 JSON 时保留原始文本。
      }
    }
    return value;
  }
}

/** Returns object candidates, including common result/content/output envelopes. */
export function toolValueRecords(value: unknown, maxDepth = 3): ToolRecord[] {
  const parsed = parseToolValue(value);
  if (maxDepth > 0 && typeof parsed === 'string' && parsed !== value) return toolValueRecords(parsed, maxDepth - 1);
  if (Array.isArray(parsed) && maxDepth > 0) return parsed.flatMap(item => toolValueRecords(item, maxDepth - 1));
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return [];
  const record = parsed as ToolRecord;
  const records: ToolRecord[] = [record];
  if (maxDepth <= 0) return records;
  for (const key of ['result', 'output', 'data', 'content', 'text', 'arguments', 'structuredContent', 'tool_result', 'toolResult']) {
    const nested = record[key];
    if (nested === undefined || nested === parsed) continue;
    records.push(...toolValueRecords(nested, maxDepth - 1));
  }
  return records;
}

export function findAsyncAgentLaunch(value: unknown): ToolRecord | null {
  return toolValueRecords(value).find((record) =>
    record.status === 'async_launched' && typeof record.agentId === 'string' && record.agentId.trim().length > 0
  ) || null;
}

export function isAsyncAgentLaunch(value: unknown): boolean {
  return findAsyncAgentLaunch(value) !== null;
}
