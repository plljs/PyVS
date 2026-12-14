import { memo, useMemo } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { translateCurrent } from '../../i18n';
import { ResourceLink } from '../common/ResourceLink';
import { ChatMediaCard } from '../common/ChatMediaCard';
import { CodeBlock } from '../common/CodeBlock';
import { resourceUrlTransform } from '../../utils/resourceLinks';

const REMARK_PLUGINS = [remarkGfm];

/**
 * 把 Markdown 按“空行分隔的顶层块”切开，围栏代码块内部的空行不算分隔。
 * 流式输出时只有最后一块在变，前面的块内容不变 -> memo 命中 -> 不再重新解析。
 * 引用式链接定义（`[x]: url`）和列表跨空行会被切开，这类情况退化为
 * 单块整体渲染，保证正确性优先。
 */
export function splitMarkdownBlocks(text: string): string[] {
  if (!text) return [''];
  // 引用定义、脚注可能跨块引用，保持整体渲染。
  if (/^\s{0,3}\[[^\]]+\]:\s*\S/m.test(text)) return [text];
  const lines = text.split('\n');
  const blocks: string[] = [];
  let current: string[] = [];
  let fence: string | null = null;
  let inList = false;
  const flush = () => {
    if (current.length) blocks.push(current.join('\n'));
    current = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fenceMatch = /^\s{0,3}(`{3,}|~{3,})/.exec(line);
    if (fenceMatch) {
      if (fence === null) fence = fenceMatch[1][0];
      else if (fenceMatch[1][0] === fence) fence = null;
    }
    current.push(line);
    if (fence !== null) continue;
    if (/^\s*([-*+]|\d+[.)])\s+/.test(line)) inList = true;
    // 空行：如果后面还是缩进内容或列表项，说明列表/引用还没结束，不切。
    if (line.trim() === '') {
      const next = lines[i + 1];
      if (next === undefined) continue;
      const continues = /^\s+\S/.test(next) || (inList && /^\s*([-*+]|\d+[.)])\s+/.test(next)) || /^\s*>/.test(next) && /^\s*>/.test(lines[i - 1] ?? '');
      if (continues) continue;
      inList = false;
      flush();
    }
  }
  flush();
  return blocks.length ? blocks : [text];
}

type BlockProps = { text: string; components: Components };

const MarkdownBlock = memo(function MarkdownBlock({ text, components }: BlockProps) {
  return (
    <ReactMarkdown remarkPlugins={REMARK_PLUGINS} urlTransform={resourceUrlTransform} components={components}>
      {text}
    </ReactMarkdown>
  );
});

export const MarkdownContent = memo(function MarkdownContent({ text, components }: BlockProps) {
  const blocks = useMemo(() => splitMarkdownBlocks(text), [text]);
  return <>{blocks.map((block, index) => <MarkdownBlock key={index} text={block} components={components} />)}</>;
});

const mediaCard = ({ src, alt }: { src?: string | Blob; alt?: string }) => {
  const source = typeof src === 'string' ? src : '';
  return <ChatMediaCard media={{ src: source, title: alt || translateCurrent('ui.text.08491f93c0e2'), kind: source.startsWith('data:audio/') ? 'audio' : 'image' }} />;
};

function makeComponents(blockClass: string, extra: Partial<Components> = {}): Components {
  return {
    a: ({ href, children }) => <ResourceLink href={href}>{children}</ResourceLink>,
    img: mediaCard as Components['img'],
    // @ts-expect-error - react-markdown types issue
    code({ inline: _inline, className, children, ...props }) {
      const match = /language-(\w+)/.exec(className || '');
      const codeString = String(children).replace(/\n$/, '');
      const isBlockCode = Boolean(match) || codeString.includes('\n');
      if (isBlockCode) {
        return <div className={blockClass}><CodeBlock code={codeString} language={match?.[1]} /></div>;
      }
      return (
        <code
          className="inline rounded-sm px-1 py-0.5 align-baseline text-[12px]"
          style={{ backgroundColor: 'var(--color-bg-secondary)', color: 'var(--color-accent)' }}
          {...props}
        >
          {children}
        </code>
      );
    },
    ...extra,
  };
}

export const ANSWER_MD_COMPONENTS: Components = makeComponents('my-3');

export const THINKING_MD_COMPONENTS: Components = makeComponents('my-1', {
  p: ({ children }) => <p className="m-0">{children}</p>,
  ul: ({ children }) => <ul className="my-0.5 list-disc pl-5">{children}</ul>,
  ol: ({ children }) => <ol className="my-0.5 list-decimal pl-5">{children}</ol>,
  li: ({ children }) => <li className="my-0">{children}</li>,
  strong: ({ children }) => <strong style={{ color: 'var(--color-text-primary)' }}>{children}</strong>,
});
