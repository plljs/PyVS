import { useShallow } from 'zustand/react/shallow';
import { currentLocale } from '../../i18n';
import { translateCurrent, useI18n as useLocaleRefresh } from "../../i18n";
import clsx from 'clsx';
import { useEffect } from 'react';
import { useConfigStore } from '../../stores/useConfigStore';
import { useUsageStore } from '../../stores/useUsageStore';
import { useSessionStatsStore } from '../../stores/useSessionStatsStore';
import { useMessageStore } from '../../stores/useMessageStore';
import { usePermissionStore } from '../../stores/usePermissionStore';
import { useUIStore } from '../../stores/useUIStore';
import { useSessionStore } from '../../stores/useSessionStore';
import { useI18n } from '../../i18n';
import { useState } from 'react';

interface StatusBarProps {
  className?: string;
}

export function StatusBar({ className }: StatusBarProps) {
  useLocaleRefresh();
  const { config } = useConfigStore();
  const { todayTokens, todayRequests, fetchUsageStats } = useUsageStore(useShallow((s) => ({ todayTokens: s.todayTokens, todayRequests: s.todayRequests, fetchUsageStats: s.fetchUsageStats })));
  const { stats, calculateStats } = useSessionStatsStore();
  const messages = useMessageStore(s => s.messages);
  const currentSessionId = useSessionStore(s => s.currentSession?.id);
  const isQuerying = useMessageStore(s => s.isQuerying);
  const pendingPermissions = usePermissionStore(s => s.requests.length);
  const refreshPendingPermissions = usePermissionStore(s => s.refreshPendingPermissions);
  const setShowPermissionDialog = useUIStore(s => s.setShowPermissionDialog);
  const { t } = useI18n();
  const [turnStartedAt, setTurnStartedAt] = useState<number | null>(null);
  const [now, setNow] = useState(Date.now());

  // 当消息变化时更新统计
  useEffect(() => {
    calculateStats();
  }, [messages.length, calculateStats]);

  // 每秒更新统计以获取会话时长
  useEffect(() => {
    const interval = setInterval(() => {
      calculateStats();
      setNow(Date.now());
    }, 1000);
    return () => clearInterval(interval);
  }, [calculateStats]);

  useEffect(() => {
    if (isQuerying && !turnStartedAt) {
      setTurnStartedAt(Date.now());
    } else if (!isQuerying && turnStartedAt) {
      setTurnStartedAt(null);
    }
  }, [isQuerying, turnStartedAt]);

  useEffect(() => {
    // Usage is persisted by the Rust runtime after each response. Refresh on
    // session changes and periodically so the status bar never remains on the
    // value captured when the layout first mounted.
    void fetchUsageStats();
    // 流式输出或窗口隐藏时不轮询：usage 事件会在回合结束时主动刷新。
    const interval = window.setInterval(() => {
      if (document.visibilityState === 'hidden' || useMessageStore.getState().isQuerying) return;
      void fetchUsageStats();
    }, 5000);
    return () => window.clearInterval(interval);
  }, [fetchUsageStats, currentSessionId]);

  // 基于模型的 Token 限制
  const tokenLimit = config?.model?.includes('opus') ? 200000 : 128000;
  const progress = Math.min((stats.estimatedTokens / tokenLimit) * 100, 100);
  const activeTools = messages
    .flatMap((message) => message.tool_uses || [])
    .filter((tool) => tool.status === 'running' || tool.status === 'permission_requested')
    .length;
  const runtimeStatus = pendingPermissions > 0
    ? t('status.waitingPermissions', { count: pendingPermissions })
    : activeTools > 0
      ? t('status.executingTools', { count: activeTools })
      : isQuerying
        ? t('status.requesting')
        : t('status.idle');
  const turnDuration = turnStartedAt ? Math.max(0, Math.floor((now - turnStartedAt) / 1000)) : 0;

  const reopenPermissionQueue = async () => {
    try {
      await refreshPendingPermissions();
    } catch (error) {
      console.warn('[permission-status] refresh pending failed', error);
    } finally {
      if (usePermissionStore.getState().requests.length > 0) {
        setShowPermissionDialog(true);
      }
    }
  };

  // 格式化会话时长
  const formatDuration = (seconds: number): string => {
    const hours = Math.floor(seconds / 3600);
    const minutes = Math.floor((seconds % 3600) / 60);
    const secs = seconds % 60;
    if (hours > 0) {
      return `${hours}h ${minutes}m ${secs}s`;
    } else if (minutes > 0) {
      return `${minutes}m ${secs}s`;
    } else {
      return `${secs}s`;
    }
  };

  return (
    <div
      className={clsx('status-bar flex items-center justify-between gap-4 overflow-x-auto px-4 text-[11px]', className)}
      style={{
        borderColor: 'color-mix(in srgb, var(--color-border) 70%, transparent)',
        color: 'var(--color-text-secondary)',
      }}
    >
      {/* 左侧信息 */}
      <div className="flex shrink-0 items-center gap-2.5">
        <span>{t('status.model')}: {config?.model || t('common.notConfigured')}</span>
        <span className="opacity-35">/</span>
        <span>{t('status.provider')}: {config?.provider || 'N/A'}</span>
        <span className="opacity-35">/</span>
        <span>{t('status.messages')}: {stats.messageCount}</span>
        <span className="opacity-35">/</span>
        <span>{t('status.session')}: {(stats.estimatedTokens / 1000).toFixed(1)}K tokens</span>
        <span className="opacity-35">/</span>
        <span>{t('status.duration')}: {formatDuration(stats.sessionDuration)}</span>
        <span className="opacity-35">/</span>
        {(pendingPermissions > 0 || activeTools > 0) ? (
          <button
            type="button"
            onClick={() => void reopenPermissionQueue()}
            className="cursor-pointer underline-offset-2 hover:underline"
            style={{ color: 'var(--color-accent)' }}
            title={t('status.openPendingPermissions')}
            aria-label={t('status.openPendingPermissions')}
          >
            {runtimeStatus}
          </button>
        ) : (
          <span>{runtimeStatus}</span>
        )}
        {turnStartedAt && (
          <>
            <span className="opacity-35">/</span>
            <span>{t('status.thisTurn')}: {formatDuration(turnDuration)}</span>
          </>
        )}
      </div>

      {/* 右侧信息 - 今日用量 */}
      <div className="flex shrink-0 items-center gap-2.5">
        <span>
          {t('status.today')}: {todayRequests} {t('status.requests')}
        </span>
        <span className="opacity-35">/</span>
        <span className="flex items-center gap-2">
          {t('status.tokens')}: {todayTokens.toLocaleString(currentLocale())}  {translateCurrent("ui.text.8f592ad1c975")} {stats.estimatedTokens.toLocaleString(currentLocale())}  {translateCurrent("ui.text.a63280253f17")} <div className="h-1 w-16 rounded-full overflow-hidden" style={{ backgroundColor: 'var(--color-bg-tertiary)' }}>
            <div
              className="h-full bg-accent transition-all"
              style={{ width: `${progress}%` }}
            />
          </div>
        </span>
      </div>
    </div>
  );
}
