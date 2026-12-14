import { invoke } from '@tauri-apps/api/core';

const ALWAYS_ALLOW_KEY = 'poemai.clipboard.read.alwaysAllow';

export type ClipboardReadDecision = 'allow' | 'always_allow' | 'deny';

let pendingResolver: ((decision: ClipboardReadDecision) => void) | null = null;
let pendingPromise: Promise<ClipboardReadDecision> | null = null;
let permissionListener: (() => void) | null = null;

export function isClipboardReadAlwaysAllowed() {
  return localStorage.getItem(ALWAYS_ALLOW_KEY) === 'true';
}

export function setClipboardReadAlwaysAllowed(allowed: boolean) {
  if (allowed) {
    localStorage.setItem(ALWAYS_ALLOW_KEY, 'true');
  } else {
    localStorage.removeItem(ALWAYS_ALLOW_KEY);
  }
}

export function subscribeClipboardPermissionRequest(listener: () => void) {
  permissionListener = listener;
  return () => {
    if (permissionListener === listener) {
      permissionListener = null;
    }
  };
}

export function hasPendingClipboardPermissionRequest() {
  return pendingResolver !== null;
}

export function resolveClipboardPermissionRequest(decision: ClipboardReadDecision) {
  const resolver = pendingResolver;
  pendingResolver = null;
  pendingPromise = null;
  resolver?.(decision);
}

async function requestClipboardReadPermission(): Promise<ClipboardReadDecision> {
  if (isClipboardReadAlwaysAllowed()) return 'always_allow';
  if (pendingPromise) return pendingPromise;

  pendingPromise = new Promise((resolve) => {
    pendingResolver = resolve;
    permissionListener?.();
  });
  return pendingPromise;
}

export async function readClipboardTextWithPermission() {
  const decision = await requestClipboardReadPermission();
  if (decision === 'deny') return null;
  if (decision === 'always_allow') {
    setClipboardReadAlwaysAllowed(true);
  }
  return await invoke<string>('read_clipboard_text');
}

export async function writeClipboardText(text: string) {
  try {
    await invoke('write_clipboard_text', { text });
    return;
  } catch (error) {
    console.warn('Native clipboard write failed, falling back to web clipboard:', error);
  }

  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }

  document.execCommand('copy');
}
