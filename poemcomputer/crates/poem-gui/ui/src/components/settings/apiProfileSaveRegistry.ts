import { registerSettingsEditor, type SettingsEditor, type SettingsSaveContext } from './settingsDrafts';
type ApiProfileSaveHandler = (context?: SettingsSaveContext) => Promise<void>;

let handler: ApiProfileSaveHandler | null = null;

export function registerApiProfileSaveHandler(next: ApiProfileSaveHandler, editor?: Omit<SettingsEditor, 'save'>): () => void {
  handler = next;
  const unregister = editor ? registerSettingsEditor('api-profile', { ...editor, save: next }) : () => {};
  return () => {
    unregister();
    if (handler === next) handler = null;
  };
}

export async function flushApiProfileSave(): Promise<void> {
  if (handler) await handler();
}
