//! Toast 通知工具函数

import { useUIStore } from '../stores/useUIStore';

export function showSuccess(message: string) {
  useUIStore.getState().addToast({
    type: 'success',
    message,
  });
}

export function showError(message: string) {
  useUIStore.getState().addToast({
    type: 'error',
    message,
  });
}

export function showWarning(message: string) {
  useUIStore.getState().addToast({
    type: 'warning',
    message,
  });
}

export function showInfo(message: string) {
  useUIStore.getState().addToast({
    type: 'info',
    message,
  });
}