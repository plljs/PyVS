import { useEffect, useId, useRef, useState } from 'react';
import { Check, ChevronDown, Copy, Pencil } from 'lucide-react';
import { translateCurrent, useI18n } from '../../i18n';
import { writeClipboardText } from '../../services/clipboardService';
import { useUIStore } from '../../stores/useUIStore';
import { previewContext, type EditPreview } from '../../utils/editPreview';
import { HighlightedDiff } from '../layout/HighlightedDiff';
import '../layout/fileReview.css';
import './editDiff.css';

export function EditDiffCard({ preview, toolName, collapseSignal, expandSignal }: {
  preview: EditPreview; toolName: string; collapseSignal?: number; expandSignal?: number;
}) {
  useI18n();
  const [expanded, setExpanded] = useState(true);
  const [fullContext, setFullContext] = useState(false);
  const [lineLimit, setLineLimit] = useState(3000);
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const id = useId();
  useEffect(() => () => clearTimeout(timer.current), []);
  useEffect(() => { if (collapseSignal !== undefined) setExpanded(false); }, [collapseSignal]);
  useEffect(() => { if (expandSignal !== undefined) setExpanded(true); }, [expandSignal]);
  const copy = async () => {
    const text = [`--- ${preview.path}`, `+++ ${preview.path}`, ...preview.blocks.flatMap(block => {
      const lines = fullContext ? block.lines : previewContext(block.lines);
      // Each contiguous range is its own unified hunk, including hidden context boundaries.
      const hunks: typeof lines[] = [];
      for (const line of lines) {
        const hunk = hunks[hunks.length - 1];
        if (!hunk || hunk[hunk.length - 1].index + 1 !== line.index) hunks.push([line]);
        else hunk.push(line);
      }
      return hunks.flatMap(hunk => [
        `@@ -${hunk.find(line => line.oldLine !== null)?.oldLine ?? 0},${hunk.filter(line => line.kind !== 'add').length} +${hunk.find(line => line.newLine !== null)?.newLine ?? 0},${hunk.filter(line => line.kind !== 'remove').length} @@`,
        ...hunk.map(line => `${line.kind === 'add' ? '+' : line.kind === 'remove' ? '-' : ' '}${line.text}`),
      ]);
    })].join('\n');
    try {
      await writeClipboardText(text);
      setCopied(true);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), 1800);
    } catch {
      useUIStore.getState().addToast({ type: 'error', message: translateCurrent('gui.clipboardFailed') });
    }
  };
  return <section className="edit-diff-card" role="listitem" data-tool-name={toolName} data-search-source="tool_call">
    <button type="button" className="edit-diff-heading" title={toolName} aria-expanded={expanded} aria-controls={id} onClick={() => setExpanded(value => !value)}>
      <Pencil size={17} aria-hidden="true" /><span>{translateCurrent('tool.editedFiles')}</span>
      <ChevronDown size={14} className={expanded ? '' : '-rotate-90'} aria-hidden="true" />
    </button>
    {expanded && <div className="edit-diff-panel" id={id}>
      <div className="edit-diff-toolbar">
        <span className="edit-diff-filename" title={preview.path}>{preview.path.split('/').pop()}</span>
        <span className="edit-diff-counts"><span>+{preview.added}</span><span>-{preview.removed}</span></span>
        <button type="button" className="edit-diff-copy" title={translateCurrent(copied ? 'prompts.copied' : 'tool.copyDiff')}
          aria-label={translateCurrent(copied ? 'prompts.copied' : 'tool.copyDiff')} onClick={() => void copy()}>
          {copied ? <Check size={15} /> : <Copy size={15} />}
        </button>
      </div>
      <div className="edit-diff-scroll" tabIndex={0} role="region" aria-label={preview.path}>
        {preview.blocks.map((block, index) => {
          const visible = fullContext ? block.lines : previewContext(block.lines);
          const trailing = visible.length ? block.lines.length - 1 - visible[visible.length - 1].index : 0;
          return <div key={index}>
            <HighlightedDiff path={preview.path} before={block.before} after={block.after}
              lines={visible.slice(0, lineLimit)} onExpand={() => setFullContext(true)} />
            {!visible.length && <p className="review-empty">{translateCurrent('ui.text.4968b73d2ebe')}</p>}
            {!fullContext && trailing > 0 && <button type="button" className="review-diff-gap" onClick={() => setFullContext(true)}>{translateCurrent('changes.review.hiddenLines', { count: trailing })}</button>}
            {visible.length > lineLimit && <button type="button" className="review-diff-gap" onClick={() => setLineLimit(value => value + 3000)}>{translateCurrent('ui.text.d3ff00d1a62e')} {visible.length - lineLimit} {translateCurrent('ui.text.39aac487d527')}</button>}
            {block.before.endsWith('\n') !== block.after.endsWith('\n') && <p className="review-newline-note">{translateCurrent('ui.text.c889f1c51b30')}{translateCurrent(block.after.endsWith('\n') ? 'ui.text.7a8a11ead507' : 'ui.text.6135d4159e89')}</p>}
          </div>;
        })}
      </div>
    </div>}
  </section>;
}
