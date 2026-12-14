import { memo, type PropsWithChildren } from 'react';
import SyntaxHighlighter from 'react-syntax-highlighter/dist/esm/prism-async-light';
import createElement from 'react-syntax-highlighter/dist/esm/create-element';
import type { SyntaxHighlighterProps } from 'react-syntax-highlighter';
import { inferCodeLanguage } from '../common/CodeBlock';
import { translateCurrent } from '../../i18n';
import type { DiffLine } from '../../utils/fileChanges';

export interface ReviewLine extends DiffLine { index: number; oldLine: number | null; newLine: number | null; oldSourceLine?: number; newSourceLine?: number; }
type SyntaxNode = Parameters<NonNullable<SyntaxHighlighterProps['renderer']>>[0]['rows'][number];
const SyntaxContainer = ({ children }: PropsWithChildren) => <>{children}</>;

function stripLineEnding(node: SyntaxNode): SyntaxNode {
  if (node.type === 'text') return { ...node, value: String(node.value ?? '').replace(/\n$/, '') };
  return { ...node, children: node.children?.map((child, index, children) => index === children.length - 1 ? stripLineEnding(child) : child) };
}

function nodeText(node: SyntaxNode): string {
  return node.type === 'text' ? String(node.value ?? '') : (node.children || []).map(nodeText).join('');
}

/** Parse both complete versions separately so multiline comments retain their context. */
export const HighlightedDiff = memo(function HighlightedDiff({ path, before, after, lines, onExpand }: {
  path: string; before: string; after: string; lines: ReviewLine[]; onExpand: () => void;
}) {
  const language = inferCodeLanguage(after || before, path);
  // Keep large generated files responsive; lines outside this budget use plain text.
  const source = (code: string) => code.replace(/\r\n/g, '\n').slice(0, 200_000);
  const syntaxProps = { language, style: {}, useInlineStyles: false, wrapLines: true, PreTag: SyntaxContainer, CodeTag: SyntaxContainer };
  return <pre className="review-code" tabIndex={0} aria-label={translateCurrent('ui.text.c4080c8dd102', { p0: path })}>
    <SyntaxHighlighter {...syntaxProps} renderer={({ rows: beforeRows }) =>
      <SyntaxHighlighter {...syntaxProps} renderer={({ rows: afterRows }) => lines.map((line, index) => {
        const skipped = line.index - (index === 0 ? 0 : lines[index - 1].index + 1);
        const number = line.kind === 'remove' ? line.oldLine : line.newLine;
        const sourceLine = (line.kind === 'remove' ? line.oldSourceLine : line.newSourceLine) ?? number;
        const row = (line.kind === 'remove' ? beforeRows : afterRows)[(sourceLine || 1) - 1];
        const highlightedRow = row && stripLineEnding(row);
        return <div key={line.index} className="review-code-row">
          {skipped > 0 && <button type="button" className="review-diff-gap" onClick={onExpand}>{translateCurrent('changes.review.hiddenLines', { count: skipped })}</button>}
          <div className={`review-diff-line review-diff-${line.kind}`} data-old-line={line.oldLine ?? undefined} data-new-line={line.newLine ?? undefined}>
            <span className="review-line-number" aria-hidden="true">{number}</span>
            <span className="review-line-sign" aria-hidden="true">{line.kind === 'add' ? '+' : line.kind === 'remove' ? '−' : ' '}</span>
            <code className="review-code-text">{highlightedRow && nodeText(highlightedRow) === line.text ? createElement({ node: highlightedRow, stylesheet: {}, useInlineStyles: false, key: line.index }) : line.text || ' '}</code>
          </div>
        </div>;
      })}>{source(after)}</SyntaxHighlighter>
    }>{source(before)}</SyntaxHighlighter>
  </pre>;
});
