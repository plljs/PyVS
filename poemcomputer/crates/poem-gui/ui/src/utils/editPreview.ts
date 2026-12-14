import { collectFileChanges, diffLines, displayFilePath, type DiffLine } from './fileChanges';
import { toolValueRecords, type ToolRecord } from './toolValues';

export interface EditPreviewLine extends DiffLine {
  index: number;
  oldLine: number | null;
  newLine: number | null;
  oldSourceLine?: number;
  newSourceLine?: number;
}
export interface EditPreviewBlock { before: string; after: string; lines: EditPreviewLine[] }
export interface EditPreview { path: string; blocks: EditPreviewBlock[]; added: number; removed: number }
const string = (...values: unknown[]) => values.find(value => typeof value === 'string') as string | undefined;

/** Read persisted results and live transport envelopes without reading today's file from disk. */
export function editPreview(toolName: string, input: unknown, result: unknown): EditPreview | null {
  const name = toolName.trim().toLowerCase();
  if (!['edit', 'multiedit'].includes(name)) return null;
  const args = toolValueRecords(input, 8).find(value => ['file_path', 'filePath', 'path'].some(key => typeof value[key] === 'string'));
  const output = toolValueRecords(result, 8).find(value =>
    Array.isArray(value.structuredPatch) || 'originalFile' in value ||
    (typeof value.oldString === 'string' && typeof value.newString === 'string') ||
    (typeof value.old_string === 'string' && typeof value.new_string === 'string') || Array.isArray(value.edits));
  if (!output) return null;
  const value: ToolRecord = { ...args, ...output };
  const path = string(output.filePath, output.file_path, output.path, args?.file_path, args?.filePath, args?.path);
  if (!path) return null;
  value.filePath = path;
  value.oldString = string(output.oldString, output.old_string, args?.old_string, args?.oldString);
  value.newString = string(output.newString, output.new_string, args?.new_string, args?.newString);
  value.replaceAll = output.replaceAll ?? output.replace_all ?? args?.replace_all ?? args?.replaceAll;
  if (Array.isArray(value.edits)) value.edits = value.edits.map(edit => {
    if (!edit || typeof edit !== 'object') return edit;
    const item = edit as ToolRecord;
    return { ...item, oldString: item.oldString ?? item.old_string, newString: item.newString ?? item.new_string,
      replaceAll: item.replaceAll ?? item.replace_all };
  });
  const file = collectFileChanges([{ tool_name: name, result: value, success: true, status: 'complete' }])[0];
  let blocks: EditPreviewBlock[];
  const hasPatch = Array.isArray(value.structuredPatch) && value.structuredPatch.length > 0;
  // Keep changes near the end of large files inside the highlighter's source budget.
  if (file && (!hasPatch || Math.max(file.before.length, file.after.length) <= 200_000)) {
    let oldLine = 0, newLine = 0;
    const lines = diffLines(file.before, file.after).map((line, index) => ({ ...line, index,
      oldLine: line.kind === 'add' ? null : ++oldLine, newLine: line.kind === 'remove' ? null : ++newLine }));
    blocks = [{ before: file.before, after: file.after, lines }];
  } else if (Array.isArray(value.structuredPatch) && value.structuredPatch.length) {
    blocks = value.structuredPatch.flatMap(hunk => {
      if (!hunk || !Array.isArray(hunk.lines)) return [];
      let oldLine = Number.isInteger(hunk.oldStart) ? hunk.oldStart : null;
      let newLine = Number.isInteger(hunk.newStart) ? hunk.newStart : null;
      const before: string[] = [], after: string[] = [], lines: EditPreviewLine[] = [];
      for (const raw of hunk.lines) {
        if (typeof raw !== 'string' || ![' ', '+', '-'].includes(raw[0])) continue;
        const kind = raw[0] === '+' ? 'add' : raw[0] === '-' ? 'remove' : 'same';
        const text = raw.slice(1);
        const row: EditPreviewLine = { kind, text, index: lines.length, oldLine: null, newLine: null };
        if (kind !== 'add') { before.push(text); row.oldSourceLine = before.length; row.oldLine = oldLine; if (oldLine !== null) oldLine++; }
        if (kind !== 'remove') { after.push(text); row.newSourceLine = after.length; row.newLine = newLine; if (newLine !== null) newLine++; }
        lines.push(row);
      }
      return lines.length ? [{ before: before.join('\n'), after: after.join('\n'), lines }] : [];
    });
  } else if (typeof value.oldString === 'string' && typeof value.newString === 'string') {
    let oldSourceLine = 0, newSourceLine = 0;
    blocks = [{ before: value.oldString, after: value.newString,
      lines: diffLines(value.oldString, value.newString).map((line, index) => ({ ...line, index,
        oldLine: null, newLine: null, oldSourceLine: line.kind === 'add' ? undefined : ++oldSourceLine,
        newSourceLine: line.kind === 'remove' ? undefined : ++newSourceLine })) }];
  } else return null;
  if (!blocks.length) return null;
  const lines = blocks.flatMap(block => block.lines);
  return { path: displayFilePath(path), blocks, added: lines.filter(line => line.kind === 'add').length,
    removed: lines.filter(line => line.kind === 'remove').length };
}

export function previewContext(lines: EditPreviewLine[]): EditPreviewLine[] {
  const visible = new Set<number>();
  for (let i = 0; i < lines.length; i++) if (lines[i].kind !== 'same') {
    for (let j = Math.max(0, i - 3); j <= Math.min(lines.length - 1, i + 3); j++) visible.add(j);
  }
  return lines.filter((_, index) => visible.has(index));
}
