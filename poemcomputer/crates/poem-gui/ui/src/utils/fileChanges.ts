import type { ToolResult } from '../stores/useMessageStore';
import { toolValueRecords } from './toolValues';

export interface FileRevision { before: string; after: string; toolName: string; toolUseId?: string }
export interface FileChange { path: string; before: string; after: string; created: boolean; revisions?: FileRevision[] }
export interface DiffLine { kind: 'same' | 'add' | 'remove'; text: string }
const normalize = (text: string) => text.replace(/\r\n/g, '\n');
export function displayFilePath(path: string): string {
  return path.replace(/^\\\\\?\\UNC\\/i, '\\\\').replace(/^\\\\\?\\(?=[a-z]:\\)/i, '').replace(/\\/g, '/');
}

/** Only completed, successful file tools with reproducible checkpoints qualify. */
export function collectFileChanges(tools: ToolResult[]): FileChange[] {
  const files = new Map<string, FileChange>();
  const discontinuous = new Set<string>();
  for (const tool of tools) {
    if (!tool.success || tool.error || (tool.status && tool.status !== 'complete')) continue;
    const name = tool.tool_name.toLowerCase();
    if (!['write', 'edit', 'multiedit'].includes(name)) continue;
    const record = toolValueRecords(tool.result).find(r => typeof r.filePath === 'string' && ('originalFile' in r));
    if (!record || (record.originalFile !== null && typeof record.originalFile !== 'string')) continue;
    const before = normalize((record.originalFile as string | null) ?? '');
    let after = before;
    const revisions: FileRevision[] = [];
    if (name === 'write') {
      if (typeof record.content !== 'string') continue;
      after = normalize(record.content);
      revisions.push({ before, after, toolName: tool.tool_name, toolUseId: tool.tool_use_id || undefined });
    } else {
      const edits = name === 'multiedit' ? record.edits : [record];
      if (!Array.isArray(edits)) continue;
      let valid = true;
      for (const edit of edits) {
        if (!edit || typeof edit.oldString !== 'string' || typeof edit.newString !== 'string') { valid = false; break; }
        const stepBefore = after;
        const old = normalize(edit.oldString), next = normalize(edit.newString);
        if (!old) {
          if (name === 'edit' && after.trim()) { valid = false; break; }
          after = next;
        } else if (!after.includes(old)) { valid = false; break; }
        else after = edit.replaceAll ? after.split(old).join(next) : after.replace(old, () => next);
        revisions.push({ before: stepBefore, after, toolName: tool.tool_name, toolUseId: tool.tool_use_id || undefined });
      }
      if (!valid) continue;
    }
    const path = displayFilePath(record.filePath as string);
    const key = /^[a-z]:\//i.test(path) || path.startsWith('//') ? path.toLowerCase() : path;
    const previous = files.get(key);
    // Do not merge across unrecorded external changes.
    if (discontinuous.has(key)) continue;
    if (previous && previous.after !== before) { files.delete(key); discontinuous.add(key); continue; }
    files.set(key, { path, before: previous?.before ?? before, after, created: previous?.created ?? record.originalFile === null, revisions: [...(previous?.revisions || []), ...revisions] });
  }
  return [...files.values()].filter(file => file.before !== file.after || file.created || (file.revisions?.length || 0) > 1);
}

/** Bounded line diff: large replacements avoid quadratic memory/time. */
export function diffLines(before: string, after: string): DiffLine[] {
  const lines = (text: string) => text ? normalize(text).replace(/\n$/, '').split('\n') : [];
  const a = lines(before), b = lines(after);
  let prefix = 0, suffix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) prefix++;
  while (suffix < a.length - prefix && suffix < b.length - prefix && a[a.length - 1 - suffix] === b[b.length - 1 - suffix]) suffix++;
  const left = a.slice(prefix, a.length - suffix), right = b.slice(prefix, b.length - suffix);
  const output: DiffLine[] = a.slice(0, prefix).map(text => ({ kind: 'same', text }));
  if ((left.length + 1) * (right.length + 1) > 250000) {
    for (const text of left) output.push({ kind: 'remove', text });
    for (const text of right) output.push({ kind: 'add', text });
  } else {
    const width = right.length + 1;
    const table = new Uint32Array((left.length + 1) * width);
    for (let i = left.length - 1; i >= 0; i--) for (let j = right.length - 1; j >= 0; j--)
      table[i * width + j] = left[i] === right[j] ? table[(i + 1) * width + j + 1] + 1 : Math.max(table[(i + 1) * width + j], table[i * width + j + 1]);
    let i = 0, j = 0;
    while (i < left.length || j < right.length) {
      if (i < left.length && j < right.length && left[i] === right[j]) output.push({ kind: 'same', text: left[i++] }), j++;
      else if (i < left.length && (j === right.length || table[(i + 1) * width + j] >= table[i * width + j + 1])) output.push({ kind: 'remove', text: left[i++] });
      else output.push({ kind: 'add', text: right[j++] });
    }
  }
  for (const text of a.slice(a.length - suffix)) output.push({ kind: 'same', text });
  return output;
}
