import { formatInvokeError } from '../utils/errors';
import { translateCurrent } from "../i18n";
import { invoke } from '@tauri-apps/api/core';
import { writeClipboardText } from './clipboardService';
import { useUIStore } from '../stores/useUIStore';

export async function changedFileAction(path: string, action: 'vscode' | 'reveal' | 'copy') {
  try {
    if (action === 'copy') await writeClipboardText(path);
    else await invoke('open_changed_file', { path, action });
  } catch (error) {
    useUIStore.getState().addToast({ type: 'error', message: translateCurrent("ui.text.92cef0ae1892", { p0: formatInvokeError(error) }) });
  }
}
