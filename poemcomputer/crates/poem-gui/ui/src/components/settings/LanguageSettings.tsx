import { SettingsFieldHelp } from './SettingsFieldHelp';
import { Languages } from 'lucide-react';
import { initializeI18n, useI18n } from '../../i18n';
import { useConfigStore } from '../../stores/useConfigStore';

export function LanguageSettings() {
  const { config, updateConfig } = useConfigStore();
  const { t } = useI18n();

  const languages = [
    { id: 'zh-CN', label: t('gui.settings.language.zhCN'), description: t('gui.settings.language.zhCNDesc') },
    { id: 'en-US', label: t('gui.settings.language.enUS'), description: t('gui.settings.language.enUSDesc') },
  ];

  const handleLanguageChange = async (language: string) => {
    await initializeI18n(language);
    updateConfig({ language });

  };

  return (
    <div className="space-y-4">
      <label
        className="flex items-center gap-2 text-sm font-medium"
        style={{ color: 'var(--color-text-primary)' }}
      >
        <Languages className="w-4 h-4" />
        {t('settings.language')}
      </label>

      <div className="grid gap-2 sm:grid-cols-2">
        {languages.map((language) => {
          const active = (config?.language || 'zh-CN') === language.id;
          return (
            <SettingsFieldHelp helpId="LanguageSettings:choice0" key={language.id} choice><button
              key={language.id}
              type="button"
              onClick={() => handleLanguageChange(language.id)}
              className="p-4 rounded-lg text-left transition-smooth"
              style={{
                backgroundColor: active ? 'var(--color-accent)' : 'var(--color-bg-input)',
                border: `1px solid ${active ? 'var(--color-accent)' : 'var(--color-border)'}`,
                color: active ? 'white' : 'var(--color-text-primary)',
              }}
            >
              <div className="text-sm font-medium">{language.label}</div>
              <div
                className="mt-1 text-xs"
                style={{ color: active ? 'rgba(255,255,255,0.78)' : 'var(--color-text-secondary)' }}
              >
                {language.description}
              </div>
            </button></SettingsFieldHelp>
          );
        })}
      </div>
    </div>
  );
}
