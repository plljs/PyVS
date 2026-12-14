export interface ProcessTiming { role: string; status: string; processStartedAt?: number; processFinishedAt?: number }
export const isProcessActive = (status: string) => status === 'pending' || status === 'streaming';
/** Explicit round events only: message/session timestamps are not execution clocks. */
export function stampProcessStatus<T extends ProcessTiming>(message: T, status: string, now = Date.now()): T {
  if (message.role !== 'assistant') return message.status === status ? message : { ...message, status };
  const started = message.processStartedAt ?? (isProcessActive(status) ? now : undefined);
  const finished = isProcessActive(status) ? undefined : message.processFinishedAt ?? (started !== undefined ? now : undefined);
  // 状态/时间都没变时保持引用不变，避免 memo 的消息组件无谓重渲染。
  if (message.status === status && message.processStartedAt === started && message.processFinishedAt === finished) return message;
  return { ...message, status, processStartedAt: started, processFinishedAt: finished };
}
export function processElapsed(message: ProcessTiming, now: number, live: boolean): number | null {
  const start = message.processStartedAt;
  if (!Number.isFinite(start) || start === undefined || start <= 0) return null;
  const end = message.processFinishedAt ?? (live && isProcessActive(message.status) ? now : undefined);
  return end === undefined || !Number.isFinite(end) ? null : Math.max(0, end - start);
}
