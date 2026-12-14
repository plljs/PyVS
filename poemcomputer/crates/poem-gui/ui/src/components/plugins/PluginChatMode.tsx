import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { formatInvokeError } from '../../utils/errors';
import { useI18n } from '../../i18n';

interface ChatModeInfo { offered: string[]; mode: string }

/**
 * How an installed plugin takes part in ordinary chat messages. Shown only for plugins that declare
 * `ui.chatModes`; the choice is the user's alone (default off), and each mode states what it lets
 * the plugin see so the user is not surprised.
 */
export function PluginChatMode({ pluginId }: { pluginId: string }) {
  const { t } = useI18n();
  const [info, setInfo] = useState<ChatModeInfo | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    setInfo(null);
    invoke<ChatModeInfo>('get_plugin_chat_mode', { pluginId })
      .then(value => { if (active) setInfo(value); })
      .catch(reason => { if (active) setError(formatInvokeError(reason)); });
    return () => { active = false; };
  }, [pluginId]);

  if (!info || info.offered.length === 0) return error ? <p className="text-xs text-red-500">{error}</p> : null;

  const choose = async (mode: string) => {
    setBusy(true); setError('');
    try {
      await invoke('set_plugin_chat_mode', { pluginId, mode });
      setInfo({ ...info, mode });
    } catch (reason) {
      setError(formatInvokeError(reason));
    } finally {
      setBusy(false);
    }
  };

  const options = ['off', ...info.offered];
  return (
    <section className="rounded-md border p-3" style={{ borderColor: 'var(--color-border)' }}>
      <h4 className="mb-2 text-sm font-medium">{t('plugins.chatMode.title')}</h4>
      <div className="space-y-1.5">
        {options.map(mode => (
          <label key={mode} className="flex cursor-pointer items-start gap-2 text-xs">
            <input type="radio" name={`chat-mode-${pluginId}`} className="mt-0.5" checked={info.mode === mode} disabled={busy} onChange={() => void choose(mode)} />
            <span>
              <span className="font-medium">{t(`plugins.chatMode.${mode}`)}</span>
              <span className="block opacity-70">{t(`plugins.chatMode.${mode}.hint`)}</span>
            </span>
          </label>
        ))}
      </div>
      {info.mode !== 'off' && <p className="mt-2 text-xs text-amber-500">{t('plugins.chatMode.warning')}</p>}
      {error && <p className="mt-2 text-xs text-red-500">{error}</p>}
    </section>
  );
}
