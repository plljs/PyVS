import { VirtualizedMessageList } from './VirtualizedMessageList';

interface ConversationViewProps {
  className?: string;
}

// Phase 3: 使用虚拟滚动组件提升长对话性能
export function ConversationView({ className = '' }: ConversationViewProps) {
  return <VirtualizedMessageList className={className} />;
}