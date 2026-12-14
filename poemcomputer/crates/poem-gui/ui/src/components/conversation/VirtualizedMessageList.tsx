import {PluginChatCards} from '../plugins/PluginChatWorkspace';
import {useSessionStore} from '../../stores/useSessionStore';
import { memo, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useMessageStore } from '../../stores/useMessageStore';
import { MessageItem } from './MessageItem';
import type { Message } from '../../stores/useMessageStore';
import { useI18n } from '../../i18n';
import { ArrowDown } from 'lucide-react';
import { VirtualDesktopPanel } from './VirtualDesktopPanel';

interface VirtualizedMessageListProps {
  className?: string;
}

const MessageRow = memo(function MessageRow({
  message,
  sessionId,
}: {
  message: Message;
  sessionId: string;
}) {
  return (
    <div className="message-row">
      <MessageItem message={message} sessionId={sessionId} />
    </div>
  );
});

export function VirtualizedMessageList({ className = '' }: VirtualizedMessageListProps) {
  const messages = useMessageStore((state) => state.messages);
  const sessionId=useSessionStore(s=>s.currentSession?.id||'');
  const { t } = useI18n();
  const containerRef = useRef<HTMLDivElement>(null);
  const bottomRef = useRef<HTMLDivElement>(null);
  const shouldStickToBottomRef = useRef(true);
  const lastScrollTopRef = useRef(0);
  const [showJumpToBottom, setShowJumpToBottom] = useState(false);

  const scrollFrameRef = useRef<number | null>(null);
  const lastMessage = messages[messages.length - 1];
  // 每帧最多滚动一次；流式期间 effect 每个 batch 都会触发，合并后只读一次 scrollHeight。
  useLayoutEffect(() => {
    if (!shouldStickToBottomRef.current || scrollFrameRef.current !== null) return;
    scrollFrameRef.current = requestAnimationFrame(() => {
      scrollFrameRef.current = null;
      const container = containerRef.current;
      if (!container || !shouldStickToBottomRef.current) return;
      container.scrollTop = container.scrollHeight;
      lastScrollTopRef.current = container.scrollTop;
    });
  }, [
    messages.length,
    lastMessage?.content,
    lastMessage?.thinking,
    lastMessage?.tool_uses?.length,
    lastMessage?.status,
  ]);
  useEffect(() => () => {
    if (scrollFrameRef.current !== null) cancelAnimationFrame(scrollFrameRef.current);
  }, []);

  const handleScroll = () => {
    const container = containerRef.current;
    if (!container) return;
    const isUserScrollingUp = container.scrollTop < lastScrollTopRef.current;
    const distanceFromBottom = container.scrollHeight - container.scrollTop - container.clientHeight;
    if (isUserScrollingUp) {
      shouldStickToBottomRef.current = false;
    } else if (distanceFromBottom < 48) {
      shouldStickToBottomRef.current = true;
    }
    lastScrollTopRef.current = container.scrollTop;
    setShowJumpToBottom(distanceFromBottom >= 160);
  };

  const jumpToBottom = () => {
    const container = containerRef.current;
    if (!container) return;
    shouldStickToBottomRef.current = true;
    container.scrollTop = container.scrollHeight;
    lastScrollTopRef.current = container.scrollTop;
    setShowJumpToBottom(false);
  };

  if (messages.length === 0 && !sessionId) {
    return (
      <div className={`flex items-center justify-center h-full ${className}`}>
      <div className="w-full px-5 text-left animate-fade-slide">
        <div className="mb-2 text-[18px] font-semibold" style={{ color: 'var(--color-text-primary)' }}>
          {t('conversation.newSession')}
        </div>
          <div className="text-[15px] leading-7" style={{ color: 'var(--color-text-secondary)' }}>
            {t('conversation.emptyHint')}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className={`relative h-full w-full ${className}`}>
      <VirtualDesktopPanel messages={messages} />
      <div
        ref={containerRef}
        data-chat-scroll-root
        className="message-list-container h-full w-full overflow-y-auto"
        onScroll={handleScroll}
      >
        <div className="transcript-column flex w-full flex-col px-5 pb-5 pt-4">
          {messages.length===0&&<div className="py-8"><div className="mb-2 text-lg font-semibold">{t('conversation.newSession')}</div><p className="text-sm opacity-60">{t('conversation.emptyHint')}</p></div>}
          {messages.map((message) => (
            <MessageRow
              key={message.id}
              message={message}
              sessionId={sessionId}
            />
          ))}
          <PluginChatCards sessionId={sessionId}/>
          <div ref={bottomRef} />
        </div>
      </div>
      {showJumpToBottom && (
        <button
          type="button"
          onClick={jumpToBottom}
          className="absolute bottom-4 left-1/2 z-20 flex -translate-x-1/2 items-center gap-2 rounded-full border px-3 py-1.5 text-[13px] font-medium shadow-dropdown transition-fast hover:bg-black/5 dark:hover:bg-white/5"
          style={{
            backgroundColor: 'var(--color-bg-input)',
            borderColor: 'var(--color-border)',
            color: 'var(--color-text-primary)',
          }}
        >
          <ArrowDown className="h-4 w-4" />
          {t('message.newContentScrollToBottom')}
        </button>
      )}
    </div>
  );
}
