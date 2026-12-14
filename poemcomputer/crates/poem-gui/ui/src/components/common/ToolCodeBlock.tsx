import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Copy } from 'lucide-react';
import SyntaxHighlighter from 'react-syntax-highlighter/dist/esm/prism-async-light';
import { inferCodeLanguage } from './CodeBlock';
import { useI18n } from '../../i18n';
import { writeClipboardText } from '../../services/clipboardService';
import { useUIStore } from '../../stores/useUIStore';
import '../layout/fileReview.css';
import './toolCode.css';

/** Complete JSON gets indentation; arbitrary prose, source and partial JSON retain their text. */
export function formatToolCode(value: unknown): { code: string; language: string } {
  if (typeof value !== 'string') return { code: JSON.stringify(value, null, 2) ?? String(value), language: 'json' };
  let parsed: unknown = value;
  for (let depth = 0; depth < 4 && typeof parsed === 'string'; depth++) {
    const candidate = parsed.trim().replace(/^```json\s*\r?\n([\s\S]*?)\r?\n```$/i, '$1');
    try {
      const next: unknown = JSON.parse(candidate);
      // Do not change plain strings or primitive textual output such as "null".
      if (typeof next === 'string') { parsed = next; continue; }
      if (next !== null && typeof next === 'object') return { code: JSON.stringify(next, null, 2), language: 'json' };
      break;
    } catch { break; }
  }
  return { code: value, language: inferCodeLanguage(value) };
}

export function ToolCodeBlock({ code, language, title, startLine = 1, maxHeight = '280px' }: {
  code: string; language?: string; title?: string; startLine?: number; maxHeight?: string; compact?: boolean;
}) {
  const { t } = useI18n();
  const [limit, setLimit] = useState(500);
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  useEffect(() => { setLimit(500); setCopied(false); }, [code]);
  const lines = useMemo(() => code.split('\n'), [code]);
  const visible = useMemo(() => lines.slice(0, limit).join('\n'), [lines, limit]);
  const firstLine = Number.isSafeInteger(startLine) && startLine > 0 ? startLine : 1;
  const syntax = language || inferCodeLanguage(code);
  const copy = async () => {
    try {
      await writeClipboardText(code);
      setCopied(true);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), 1800);
    } catch { useUIStore.getState().addToast({ type: 'error', message: t('gui.clipboardFailed') }); }
  };
  return <div className="tool-code-card" data-language={syntax}>
    <div className="tool-code-toolbar">
      <span className="tool-code-title" title={title || syntax}>{title || (syntax === 'text' ? t('tool.outputText') : syntax.toUpperCase())}</span>
      <button type="button" className="tool-code-copy" title={t(copied ? 'prompts.copied' : 'common.copy')} aria-label={t(copied ? 'prompts.copied' : 'common.copy')} onClick={() => void copy()}>
        {copied ? <Check size={15} /> : <Copy size={15} />}
      </button>
    </div>
    <SyntaxHighlighter className="review-code tool-numbered-code" language={visible.length <= 200_000 ? syntax : 'text'} style={{}}
      useInlineStyles={false} showLineNumbers startingLineNumber={firstLine} wrapLines wrapLongLines={false}
      lineProps={{ className: 'tool-code-line' }} PreTag="div"
      lineNumberStyle={{ minWidth: `${String(firstLine + Math.min(lines.length, limit) - 1).length + 2}ch`, paddingRight: '12px', textAlign: 'right', userSelect: 'none' }}
      customStyle={{ margin: 0, padding: '6px 0', maxHeight, overflow: 'auto', background: 'var(--review-code-bg)', color: 'var(--review-code-fg)' }}
      codeTagProps={{ style: { fontFamily: 'var(--font-mono)', whiteSpace: 'pre' } }}>
      {visible}
    </SyntaxHighlighter>
    {lines.length > limit && <button type="button" className="tool-code-more" onClick={() => setLimit(value => value + 500)}>{t('tool.showMoreLines', { count: lines.length - limit })}</button>}
  </div>;
}
