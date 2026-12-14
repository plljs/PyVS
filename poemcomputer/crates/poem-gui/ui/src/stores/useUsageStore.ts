import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { formatInvokeError } from '../utils/errors';
import { showError } from '../utils/toast';

interface UsageStats {
  total_requests: number;
  total_tokens: number;
  total_cost: number;
  requests_today: number;
  tokens_today: number;
  cost_today: number;
}

interface DailyStat {
  date: string;
  requests: number;
  tokens: number;
  cost: number;
}

interface UsageState {
  stats: UsageStats | null;
  dailyStats: DailyStat[];
  todayTokens: number;
  todayRequests: number;
  loading: boolean;

  fetchUsageStats: () => Promise<void>;
  fetchDailyStats: (days?: number) => Promise<void>;
}

const defaultStats: UsageStats = {
  total_requests: 0,
  total_tokens: 0,
  total_cost: 0,
  requests_today: 0,
  tokens_today: 0,
  cost_today: 0,
};

export const useUsageStore = create<UsageState>((set) => ({
  stats: null,
  dailyStats: [],
  todayTokens: 0,
  todayRequests: 0,
  loading: false,

  fetchUsageStats: async () => {
    try {
      const stats = await invoke<UsageStats>('get_usage_stats');
      const next = stats || defaultStats;
      const prev = useUsageStore.getState();
      const unchanged = prev.stats !== null && (Object.keys(next) as Array<keyof UsageStats>).every((key) => prev.stats?.[key] === next[key]);
      if (unchanged) return;
      set({
        stats: next,
        todayTokens: stats?.tokens_today || 0,
        todayRequests: stats?.requests_today || 0,
      });
    } catch (error) {
      console.error('Failed to fetch usage stats:', error);
      showError(formatInvokeError(error));
    }
  },

  fetchDailyStats: async (days = 7) => {
    set({ loading: true });
    try {
      const dailyStats = await invoke<DailyStat[]>('get_recent_daily_stats', { days });
      set({ dailyStats: dailyStats || [], loading: false });
    } catch (error) {
      console.error('Failed to fetch daily stats:', error);
      showError(formatInvokeError(error));
      set({ loading: false });
    }
  },
}));
