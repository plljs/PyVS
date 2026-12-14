import { SettingsFieldHelp, SettingsHelpIcon } from './SettingsFieldHelp';
import { useState, useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Info, Loader2, MessageSquare, Wrench } from 'lucide-react';
import { translate, useI18n } from '../../i18n';
import { useConfigStore } from '../../stores/useConfigStore';

interface DailyStat {
  date: string;
  requests: number;
  tokens: number;
  cost: number;
}

interface UsageStats {
  total_requests: number;
  total_tokens: number;
  total_cost: number;
  requests_today: number;
  tokens_today: number;
  cost_today: number;
}

interface ChatHistoryStats {
  session_count: number;
  total_messages: number;
  user_messages: number;
  assistant_messages: number;
  system_messages: number;
  tool_result_count: number;
  error_messages: number;
  empty_sessions: number;
  longest_session_messages: number;
  latest_updated_at?: string;
  average_messages_per_session: number;
}

export function UsageSettings() {
  const { t } = useI18n();
  const language = useConfigStore((state) => state.config?.language);
  const [stats, setStats] = useState<UsageStats | null>(null);
  const [chatStats, setChatStats] = useState<ChatHistoryStats | null>(null);
  const [dailyStats, setDailyStats] = useState<DailyStat[]>([]);
  const [rangeMode, setRangeMode] = useState<'today' | '7d' | '30d' | 'custom'>('7d');
  const [customStart, setCustomStart] = useState(() => formatLocalDate(addDays(new Date(), -6)));
  const [customEnd, setCustomEnd] = useState(() => formatLocalDate(new Date()));
  const [heatmapYear, setHeatmapYear] = useState(() => new Date().getFullYear());
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    const loadData = async () => {
      try {
        const [totalStats, dailyList, historyStats] = await Promise.all([
          invoke<UsageStats>('get_usage_stats'),
          invoke<DailyStat[]>('get_daily_stats'),
          invoke<ChatHistoryStats>('get_chat_history_stats'),
        ]);
        setStats(totalStats);
        setDailyStats(dailyList);
        setChatStats(historyStats);
      } catch (error) {
        console.error('Failed to load usage stats:', error);
      } finally {
        setLoading(false);
      }
    };
    loadData();
  }, []);

  const formatNumber = (num: number) => {
    if (num >= 1000000) return `${(num / 1000000).toFixed(1)}M`;
    if (num >= 1000) return `${(num / 1000).toFixed(1)}K`;
    return num.toString();
  };

  const formatCost = (cost: number) => {
    if (cost >= 10) return `$${cost.toFixed(2)}`;
    return `$${cost.toFixed(4)}`;
  };

  const selectedRange = resolveRange(rangeMode, customStart, customEnd);
  const chartData = buildDateRange(dailyStats, selectedRange.start, selectedRange.end);
  const rangeTotals = chartData.reduce(
    (acc, day) => ({
      requests: acc.requests + day.requests,
      tokens: acc.tokens + day.tokens,
      cost: acc.cost + day.cost,
    }),
    { requests: 0, tokens: 0, cost: 0 },
  );
  const maxRequests = Math.max(...chartData.map(d => d.requests), 0);
  const maxTokens = Math.max(...chartData.map(d => d.tokens), 0);
  const hasChartData = chartData.some(d => d.requests > 0 || d.tokens > 0 || d.cost > 0);
  const chartMinWidth = Math.max(420, chartData.length * (chartData.length > 30 ? 18 : 44));
  const availableYears = buildAvailableYears(dailyStats, heatmapYear);
  const heatmapData = buildYearDays(dailyStats, heatmapYear);
  const heatmapMaxTokens = Math.max(...heatmapData.map(d => d.tokens), 0);
  const heatmapMaxRequests = Math.max(...heatmapData.map(d => d.requests), 0);
  const heatmapTotals = heatmapData.reduce(
    (acc, day) => ({
      requests: acc.requests + day.requests,
      tokens: acc.tokens + day.tokens,
      cost: acc.cost + day.cost,
      activeDays: acc.activeDays + (day.requests > 0 || day.tokens > 0 || day.cost > 0 ? 1 : 0),
    }),
    { requests: 0, tokens: 0, cost: 0, activeDays: 0 },
  );

  if (loading) {
    return (
      <div className="flex items-center justify-center py-12">
        <Loader2 className="w-6 h-6 animate-spin" style={{ color: 'var(--color-accent)' }} />
        <span className="ml-2" style={{ color: 'var(--color-text-secondary)' }}>{t('usage.loading')}</span>
      </div>
    );
  }

  return (
    <div className="space-y-6">
      <h3 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('usage.title')}<SettingsHelpIcon helpId="UsageSettings:section0" /></h3>

      <div className="grid grid-cols-2 gap-4">
        <div className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <div className="text-sm mb-1" style={{ color: 'var(--color-text-secondary)' }}>{t('usage.totalRequests')}</div>
          <div className="text-2xl font-bold" style={{ color: 'var(--color-text-primary)' }}>{formatNumber(stats?.total_requests || 0)}</div>
        </div>

        <div className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <div className="text-sm mb-1" style={{ color: 'var(--color-text-secondary)' }}>{t('usage.totalTokens')}</div>
          <div className="text-2xl font-bold" style={{ color: 'var(--color-text-primary)' }}>{formatNumber(stats?.total_tokens || 0)}</div>
        </div>

        <div className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <div className="text-sm mb-1" style={{ color: 'var(--color-text-secondary)' }}>{t('usage.totalCost')}</div>
          <div className="text-2xl font-bold" style={{ color: 'var(--color-text-primary)' }}>{formatCost(stats?.total_cost || 0)}</div>
        </div>

        <div className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
          <div className="text-sm mb-1" style={{ color: 'var(--color-text-secondary)' }}>{t('usage.todayRequests')}</div>
          <div className="text-2xl font-bold" style={{ color: 'var(--color-text-primary)' }}>{stats?.requests_today || 0}</div>
        </div>
      </div>

      <div>
        <h4 className="text-sm font-medium mb-3" style={{ color: 'var(--color-text-primary)' }}>{t('usage.chatHistory')}<SettingsHelpIcon helpId="UsageSettings:section1" /></h4>
        <div className="grid grid-cols-2 lg:grid-cols-4 gap-4">
          {[
            { icon: <MessageSquare className="w-4 h-4" />, label: t('usage.sessions'), value: formatNumber(chatStats?.session_count || 0) },
            { icon: <MessageSquare className="w-4 h-4" />, label: t('usage.messages'), value: formatNumber(chatStats?.total_messages || 0) },
            { icon: <Wrench className="w-4 h-4" />, label: t('usage.toolResults'), value: formatNumber(chatStats?.tool_result_count || 0) },
            { icon: <Info className="w-4 h-4" />, label: t('usage.errorMessages'), value: formatNumber(chatStats?.error_messages || 0) },
          ].map(item => (
            <div key={item.label} className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
              <div className="flex items-center gap-2 text-sm mb-1" style={{ color: 'var(--color-text-secondary)' }}>
                {item.icon}
                {item.label}
              </div>
              <div className="text-2xl font-bold" style={{ color: 'var(--color-text-primary)' }}>{item.value}</div>
            </div>
          ))}
        </div>
        <div className="grid grid-cols-2 lg:grid-cols-4 gap-3 mt-3 text-sm" style={{ color: 'var(--color-text-secondary)' }}>
          <div>{t('usage.userMessages')}: {formatNumber(chatStats?.user_messages || 0)}</div>
          <div>{t('usage.assistantMessages')}: {formatNumber(chatStats?.assistant_messages || 0)}</div>
          <div>{t('usage.emptySessions')}: {formatNumber(chatStats?.empty_sessions || 0)}</div>
          <div>{t('usage.averageMessages')}: {(chatStats?.average_messages_per_session || 0).toFixed(1)}</div>
        </div>
      </div>

      {/* Daily chart */}
      <div className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
        <div className="mb-3 flex flex-wrap items-start justify-between gap-3">
          <div>
            <h4 className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{rangeTitle(rangeMode, selectedRange, t)}</h4>
            <div className="mt-1 flex flex-wrap items-center gap-3 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              <span>{t('usage.requests')}: {formatNumber(rangeTotals.requests)}</span>
              <span>{t('status.tokens')}: {formatNumber(rangeTotals.tokens)}</span>
              <span>{t('usage.cost')}: {formatCost(rangeTotals.cost)}</span>
            </div>
          </div>
          <div className="flex items-center gap-3 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            <span className="inline-flex items-center gap-1.5">
              <span className="h-2 w-2 rounded-sm" style={{ backgroundColor: 'var(--color-accent)' }} />
              {t('usage.requests')}
            </span>
            <span className="inline-flex items-center gap-1.5">
              <span className="h-2 w-2 rounded-sm" style={{ backgroundColor: 'var(--color-success)' }} />
              {t('usage.tokens')}
            </span>
          </div>
        </div>
        <div className="mb-4 flex flex-wrap items-center gap-2">
          {[
            { id: 'today' as const, label: t('usage.rangeToday') },
            { id: '7d' as const, label: t('usage.range7d') },
            { id: '30d' as const, label: t('usage.range30d') },
            { id: 'custom' as const, label: t('usage.rangeCustom') },
          ].map(option => (
            <SettingsFieldHelp helpId="UsageSettings:action0" key={option.id} choice><button
              key={option.id}
              type="button"
              onClick={() => setRangeMode(option.id)}
              className="rounded-md px-3 py-1.5 text-xs transition-smooth"
              style={{
                backgroundColor: rangeMode === option.id ? 'var(--color-accent)' : 'var(--color-bg-secondary)',
                color: rangeMode === option.id ? 'white' : 'var(--color-text-secondary)',
              }}
            >
              {option.label}
            </button></SettingsFieldHelp>
          ))}
          {rangeMode === 'custom' && (
            <div className="flex flex-wrap items-center gap-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              <SettingsFieldHelp helpId="UsageSettings:0"><input
                type="date"
                value={customStart}
                onChange={(event) => setCustomStart(event.target.value)}
                className="rounded-md border px-2 py-1.5 outline-none"
                style={{
                  backgroundColor: 'var(--color-bg-secondary)',
                  borderColor: 'var(--color-border)',
                  color: 'var(--color-text-primary)',
                }}
              /></SettingsFieldHelp>
              <span>{t('usage.to')}</span>
              <SettingsFieldHelp helpId="UsageSettings:1"><input
                type="date"
                value={customEnd}
                onChange={(event) => setCustomEnd(event.target.value)}
                className="rounded-md border px-2 py-1.5 outline-none"
                style={{
                  backgroundColor: 'var(--color-bg-secondary)',
                  borderColor: 'var(--color-border)',
                  color: 'var(--color-text-primary)',
                }}
              /></SettingsFieldHelp>
            </div>
          )}
        </div>
        <div className="overflow-x-auto">
          <div className="relative h-56" style={{ minWidth: `${chartMinWidth}px` }}>
            <div
              className="absolute inset-x-0 top-0 bottom-7 rounded-md"
              style={{
                background:
                  'linear-gradient(to top, var(--color-border) 1px, transparent 1px), linear-gradient(to top, var(--color-border) 1px, transparent 1px)',
                backgroundSize: '100% 25%, 100% 50%',
                opacity: 0.45,
              }}
            />
            {!hasChartData && (
              <div
                className="absolute inset-x-0 top-0 bottom-7 flex items-center justify-center text-sm"
                style={{ color: 'var(--color-text-secondary)' }}
              >
                {t('usage.noData')}
              </div>
            )}
            <div className="relative flex h-full items-end gap-2 pb-7">
              {chartData.map(day => {
                const requestPct = maxRequests > 0 ? Math.max((day.requests / maxRequests) * 100, day.requests > 0 ? 6 : 0) : 0;
                const tokenPct = maxTokens > 0 ? Math.max((day.tokens / maxTokens) * 100, day.tokens > 0 ? 6 : 0) : 0;
                return (
                  <div key={day.date} className="relative flex h-full min-w-0 flex-1 flex-col justify-end">
                    <div className="flex h-[calc(100%-28px)] items-end justify-center gap-1 px-1">
                      <div
                        className="w-full max-w-[18px] rounded-t transition-smooth"
                        title={`${day.date} {t('usage.requests')} ${day.requests}`}
                        style={{
                          height: requestPct > 0 ? `${requestPct}%` : '2px',
                          backgroundColor: requestPct > 0 ? 'var(--color-accent)' : 'var(--color-bg-secondary)',
                          opacity: requestPct > 0 ? 0.95 : 0.65,
                        }}
                      />
                      <div
                        className="w-full max-w-[18px] rounded-t transition-smooth"
                        title={`${day.date} tokens ${formatNumber(day.tokens)}`}
                        style={{
                          height: tokenPct > 0 ? `${tokenPct}%` : '2px',
                          backgroundColor: tokenPct > 0 ? 'var(--color-success)' : 'var(--color-bg-secondary)',
                          opacity: tokenPct > 0 ? 0.85 : 0.65,
                        }}
                      />
                    </div>
                    <div
                      className="absolute bottom-0 left-1/2 -translate-x-1/2 whitespace-nowrap text-[11px]"
                      style={{ color: 'var(--color-text-secondary)' }}
                    >
                      {formatAxisDate(day.date, chartData.length)}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        </div>
        {chartData.length > 30 && (
          <div className="mt-2 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            {t('usage.rangeScrollHint', { count: chartData.length })}
          </div>
        )}
      </div>

      <div className="p-4 rounded-lg" style={{ backgroundColor: 'var(--color-bg-main)' }}>
        <div className="mb-4 flex flex-wrap items-start justify-between gap-3">
          <div>
            <h4 className="text-sm font-medium" style={{ color: 'var(--color-text-primary)' }}>{t('usage.heatmapTitle')}<SettingsHelpIcon helpId="UsageSettings:section3" /></h4>
            <div className="mt-1 flex flex-wrap items-center gap-3 text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              <span>{heatmapYear} {t('usage.year')}</span>
              <span>{t('usage.activeDays', { count: heatmapTotals.activeDays })}</span>
              <span>{t('usage.requests')} {formatNumber(heatmapTotals.requests)}</span>
              <span>{t('usage.tokens')} {formatNumber(heatmapTotals.tokens)}</span>
              <span>{t('usage.cost')} {formatCost(heatmapTotals.cost)}</span>
            </div>
          </div>
          <SettingsFieldHelp helpId="UsageSettings:2"><select
            value={heatmapYear}
            onChange={(event) => setHeatmapYear(Number(event.target.value))}
            className="rounded-md border px-2.5 py-1.5 text-xs outline-none"
            style={{
              backgroundColor: 'var(--color-bg-secondary)',
              borderColor: 'var(--color-border)',
              color: 'var(--color-text-primary)',
            }}
          >
            {availableYears.map(year => (
              <option key={year} value={year}>{year}</option>
            ))}
          </select></SettingsFieldHelp>
        </div>

        <div className="overflow-x-auto pb-1">
          <div className="min-w-[820px]">
            <div className="mb-1 grid pl-8 pr-1 text-[11px]" style={{ gridTemplateColumns: 'repeat(53, minmax(0, 1fr))', color: 'var(--color-text-secondary)' }}>
              {buildMonthLabels(heatmapYear, language).map(label => (
                <span key={`${label.month}-${label.week}`} style={{ gridColumnStart: label.week + 1 }}>
                  {label.month}
                </span>
              ))}
            </div>
            <div className="grid grid-cols-[28px_1fr] gap-2">
              <div className="grid grid-rows-7 gap-1 text-[10px] leading-3" style={{ color: 'var(--color-text-secondary)' }}>
                <span />
                <span>{t('usage.weekdayMon')}</span>
                <span />
                <span>{t('usage.weekdayWed')}</span>
                <span />
                <span>{t('usage.weekdayFri')}</span>
                <span />
              </div>
              <div
                className="grid grid-flow-col grid-rows-7 gap-1"
                style={{ gridTemplateColumns: 'repeat(53, minmax(0, 1fr))' }}
              >
                {heatmapData.map(day => (
                  <div
                    key={day.date}
                    className="aspect-square rounded-[2px]"
                    title={`${day.date} ${t('usage.requests')} ${day.requests}, ${t('usage.tokens')} ${formatNumber(day.tokens)}, ${t('usage.cost')} ${formatCost(day.cost)}`}
                    style={{
                      backgroundColor: getHeatmapColor(day, heatmapMaxTokens, heatmapMaxRequests),
                      border: '1px solid color-mix(in srgb, var(--color-border) 55%, transparent)',
                    }}
                  />
                ))}
              </div>
            </div>
            <div className="mt-3 flex items-center justify-end gap-1 text-[11px]" style={{ color: 'var(--color-text-secondary)' }}>
              <span>{t('usage.less')}</span>
              {[0, 1, 2, 3, 4].map(level => (
                <span
                  key={level}
                  className="h-3 w-3 rounded-[2px]"
                  style={{
                    backgroundColor: getHeatmapLevelColor(level),
                    border: '1px solid color-mix(in srgb, var(--color-border) 55%, transparent)',
                  }}
                />
              ))}
              <span>{t('usage.more')}</span>
            </div>
          </div>
        </div>
      </div>

      <div className="p-4 rounded-lg" style={{ backgroundColor: 'rgba(99, 102, 241, 0.1)', border: '1px solid rgba(99, 102, 241, 0.2)' }}>
        <div className="flex items-center gap-2">
          <Info className="w-5 h-5" style={{ color: 'var(--color-skill)' }} />
          <div className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
            {t('usage.rateLimitHint')}
          </div>
        </div>
      </div>
    </div>
  );
}

function resolveRange(mode: 'today' | '7d' | '30d' | 'custom', customStart: string, customEnd: string) {
  const today = new Date();
  if (mode === 'today') {
    const date = formatLocalDate(today);
    return { start: date, end: date };
  }
  if (mode === '30d') {
    return { start: formatLocalDate(addDays(today, -29)), end: formatLocalDate(today) };
  }
  if (mode === 'custom') {
    const start = customStart || formatLocalDate(addDays(today, -6));
    const end = customEnd || formatLocalDate(today);
    return start <= end ? { start, end } : { start: end, end: start };
  }
  return { start: formatLocalDate(addDays(today, -6)), end: formatLocalDate(today) };
}

function rangeTitle(mode: 'today' | '7d' | '30d' | 'custom', range: { start: string; end: string }, t: (key: string, params?: Record<string, string | number>) => string) {
  if (mode === 'today') return t('gui.search.range.today');
  if (mode === '7d') return t('gui.search.range.7d');
  if (mode === '30d') return t('gui.search.range.30d');
  return t('gui.search.range.custom', { start: range.start, end: range.end });
}

function buildAvailableYears(stats: DailyStat[], selectedYear: number) {
  const years = new Set<number>([new Date().getFullYear(), selectedYear]);
  for (const item of stats) {
    const year = Number(item.date.slice(0, 4));
    if (Number.isFinite(year)) years.add(year);
  }
  return [...years].sort((a, b) => b - a);
}

function buildYearDays(stats: DailyStat[], year: number) {
  const byDate = new Map(stats.map(item => [item.date, item]));
  const result: DailyStat[] = [];
  const cursor = new Date(year, 0, 1);
  const last = new Date(year, 11, 31);

  while (cursor.getTime() <= last.getTime()) {
    const key = formatLocalDate(cursor);
    result.push(byDate.get(key) ?? { date: key, requests: 0, tokens: 0, cost: 0 });
    cursor.setDate(cursor.getDate() + 1);
  }

  return result;
}

function buildMonthLabels(year: number, language?: string) {
  const labels: { month: string; week: number }[] = [];
  for (let month = 0; month < 12; month += 1) {
    const date = new Date(year, month, 1);
    labels.push({ month: translate(language, `gui.search.months.${month + 1}`), week: getWeekColumn(date, year) });
  }
  return labels;
}

function getWeekColumn(date: Date, year: number) {
  const start = new Date(year, 0, 1);
  const diffDays = Math.floor((date.getTime() - start.getTime()) / 86_400_000);
  return Math.floor((diffDays + start.getDay()) / 7);
}

function getHeatmapColor(day: DailyStat, maxTokens: number, maxRequests: number) {
  const value = maxTokens > 0 ? day.tokens : day.requests;
  const max = maxTokens > 0 ? maxTokens : maxRequests;
  if (value <= 0 || max <= 0) return getHeatmapLevelColor(0);
  const ratio = value / max;
  if (ratio >= 0.75) return getHeatmapLevelColor(4);
  if (ratio >= 0.45) return getHeatmapLevelColor(3);
  if (ratio >= 0.2) return getHeatmapLevelColor(2);
  return getHeatmapLevelColor(1);
}

function getHeatmapLevelColor(level: number) {
  const colors = [
    'var(--color-bg-secondary)',
    'color-mix(in srgb, var(--color-success) 28%, var(--color-bg-secondary))',
    'color-mix(in srgb, var(--color-success) 48%, var(--color-bg-secondary))',
    'color-mix(in srgb, var(--color-success) 68%, var(--color-bg-secondary))',
    'color-mix(in srgb, var(--color-success) 88%, black 8%)',
  ];
  return colors[Math.max(0, Math.min(level, colors.length - 1))];
}

function buildDateRange(stats: DailyStat[], start: string, end: string) {
  const byDate = new Map(stats.map(item => [item.date, item]));
  const result: DailyStat[] = [];
  const cursor = parseLocalDate(start);
  const last = parseLocalDate(end);

  while (cursor.getTime() <= last.getTime()) {
    const key = formatLocalDate(cursor);
    result.push(byDate.get(key) ?? { date: key, requests: 0, tokens: 0, cost: 0 });
    cursor.setDate(cursor.getDate() + 1);
  }

  return result;
}

function formatAxisDate(date: string, length: number) {
  if (length <= 1) return date;
  return length > 30 ? date.slice(5) : date.slice(5);
}

function addDays(date: Date, days: number) {
  const next = new Date(date);
  next.setDate(next.getDate() + days);
  return next;
}

function parseLocalDate(value: string) {
  const [year, month, day] = value.split('-').map(Number);
  return new Date(year, (month || 1) - 1, day || 1);
}

function formatLocalDate(date: Date) {
  const year = date.getFullYear();
  const month = `${date.getMonth() + 1}`.padStart(2, '0');
  const day = `${date.getDate()}`.padStart(2, '0');
  return `${year}-${month}-${day}`;
}
