import { create } from 'zustand';
import { useMessageStore } from './useMessageStore';
import { useSessionStore } from './useSessionStore';

interface SessionStats {
  messageCount: number;
  userMessageCount: number;
  assistantMessageCount: number;
  totalCharacters: number;
  sessionDuration: number; // in seconds
  lastActivity: number | null; // timestamp
  estimatedTokens: number; // Phase P2-D: 会话级 token 估算累计
}

interface SessionStatsState {
  stats: SessionStats;
  calculateStats: () => void;
  resetStats: () => void;
}

const initialStats: SessionStats = {
  messageCount: 0,
  userMessageCount: 0,
  assistantMessageCount: 0,
  totalCharacters: 0,
  sessionDuration: 0,
  lastActivity: null,
  estimatedTokens: 0,
};

export const useSessionStatsStore = create<SessionStatsState>((set) => ({
  stats: initialStats,

  calculateStats: () => {
    const messages = useMessageStore.getState().messages;
    const currentSession = useSessionStore.getState().currentSession;

    if (!currentSession) {
      set({ stats: initialStats });
      return;
    }

    // A context compaction replaces the old prompt with a summary. Only count
    // the active context tail so the status bar reflects the post-compression
    // token budget instead of accumulating the whole transcript forever.
    const compactedAt = messages.reduce((index, message, current) => message.status === 'context_summary' ? current : index, -1);
    const activeMessages = compactedAt >= 0 ? messages.slice(compactedAt) : messages;
    const userMessages = activeMessages.filter(m => m.role === 'user');
    const assistantMessages = activeMessages.filter(m => m.role === 'assistant');
    const totalCharacters = activeMessages.reduce((sum, m) => sum + (m.content?.length || 0), 0);

    // Phase P2-D: 会话级 token 估算（与后端 estimate_tokens 的 len/2 一致）
    const estimatedTokens = Math.ceil(totalCharacters / 2);

    // 计算会话时长
    const sessionStartTime = currentSession.created_at
      ? new Date(currentSession.created_at).getTime()
      : Date.now();
    const durationSeconds = Math.floor((Date.now() - sessionStartTime) / 1000);

    // 获取最后活动时间戳
    const lastActivity = messages.length > 0
      ? Math.max(...messages.map(m => new Date(m.timestamp).getTime()))
      : null;

    set({
      stats: {
        messageCount: activeMessages.length,
        userMessageCount: userMessages.length,
        assistantMessageCount: assistantMessages.length,
        totalCharacters,
        sessionDuration: durationSeconds,
        lastActivity,
        estimatedTokens,
      },
    });
  },

  resetStats: () => {
    set({ stats: initialStats });
  },
}));
