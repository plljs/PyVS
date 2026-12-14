import { invoke } from '@tauri-apps/api/core';
let generation = 0;
let latestReserved = 0;
// Invalidate earlier UI completions synchronously, before the IPC await.
export async function nextSessionSelectionRevision(): Promise<number> {
  const intent = ++generation;
  latestReserved = 0;
  const revision = await invoke<number>('begin_session_selection');
  if (intent === generation) latestReserved = revision;
  return revision;
}
export function isCurrentSessionSelection(revision: number): boolean {
  return latestReserved === revision;
}
export function isSessionSelectionSuperseded(error: unknown): boolean {
  return Boolean(error && typeof error === 'object' && 'code' in error && error.code === 'gui.session.selectionSuperseded');
}
