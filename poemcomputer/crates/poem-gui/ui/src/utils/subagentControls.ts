/** Shared UI policy; the native runtime remains the authority for each operation. */
export const SUBAGENT_MESSAGE_MAX_BYTES = 32 * 1024;

export function isActiveSubagent(status: string): boolean {
  return ['pending', 'running', 'working', 'waiting', 'waiting_for_message'].includes(status);
}

export function canResumeSubagent(status: string): boolean {
  return ['interrupted', 'waiting', 'waiting_for_message'].includes(status);
}

export function canMessageSubagent(status: string): boolean {
  return isActiveSubagent(status) || status === 'interrupted' || status === 'completed';
}

export function canStopSubagent(status: string): boolean {
  return isActiveSubagent(status) || status === 'interrupted';
}

export function canInterruptSubagent(status: string, backgrounded?: boolean): boolean {
  return backgrounded === true && ['running', 'working'].includes(status);
}
