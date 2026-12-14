import { useEffect, useCallback } from 'react';

interface KeyboardShortcut {
  key: string;
  ctrl?: boolean;
  shift?: boolean;
  alt?: boolean;
  action: () => void;
  description: string;
}

export function useKeyboardShortcuts(shortcuts: KeyboardShortcut[]) {
  const handleKeyDown = useCallback((event: KeyboardEvent) => {
    for (const shortcut of shortcuts) {
      const ctrlMatch = shortcut.ctrl ? (event.ctrlKey || event.metaKey) : !event.ctrlKey;
      const shiftMatch = shortcut.shift ? event.shiftKey : !event.shiftKey;
      const altMatch = shortcut.alt ? event.altKey : !event.altKey;
      const keyMatch = event.key.toLowerCase() === shortcut.key.toLowerCase();

      if (ctrlMatch && shiftMatch && altMatch && keyMatch) {
        event.preventDefault();
        shortcut.action();
        break;
      }
    }
  }, [shortcuts]);

  useEffect(() => {
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [handleKeyDown]);
}

// 预定义的快捷键
export const SHORTCUTS = {
  NEW_SESSION: { key: 'n', ctrl: true, description: 'hooks.shortcuts.newSession' },
  TOGGLE_SIDEBAR: { key: 'b', ctrl: true, description: 'hooks.shortcuts.toggleSidebar' },
  TOGGLE_SETTINGS: { key: ',', ctrl: true, description: 'hooks.shortcuts.toggleSettings' },
  SEARCH: { key: 'k', ctrl: true, description: 'hooks.shortcuts.search' },
  CLEAR_CHAT: { key: 'Delete', ctrl: true, shift: true, description: 'hooks.shortcuts.clearChat' },
  SEND_MESSAGE: { key: 'Enter', description: 'hooks.shortcuts.sendMessage' },
  NEW_LINE: { key: 'Enter', shift: true, description: 'hooks.shortcuts.newLine' },
};