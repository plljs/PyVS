/** Editors with their own storage must participate in the settings save/close contract. */
export interface SettingsSaveContext { scope: 'user' | 'workspace'; workspace: string }
export interface SettingsEditor {
  dirty: boolean;
  busy?: boolean;
  validate?: () => void;
  save: (context?: SettingsSaveContext) => Promise<void>;
  discard: () => void;
}

const editors = new Map<string, SettingsEditor>();
const listeners = new Set<() => void>();
let revision = 0;
const notify = () => { revision++; listeners.forEach(listener => listener()); };
export const subscribeSettingsDrafts = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
export const settingsDraftRevision = () => revision;
export const hasSettingsDrafts = () => [...editors.values()].some(editor => editor.dirty);
export const hasBusySettingsEditors = () => [...editors.values()].some(editor => editor.busy);

export function registerSettingsEditor(id: string, editor: SettingsEditor) {
  editors.set(id, editor);
  notify();
  return () => { if (editors.get(id) === editor) { editors.delete(id); notify(); } };
}

export async function flushSettingsDrafts(context?: SettingsSaveContext) {
  const pending = [...editors.values()].filter(editor => editor.dirty);
  // Reject invalid editors before any editor starts an independent disk write.
  pending.forEach(editor => editor.validate?.());
  for (const editor of pending) await editor.save(context);
}

export function discardSettingsDrafts() {
  [...editors.values()].forEach(editor => editor.discard());
}
