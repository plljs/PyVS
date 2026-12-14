import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { useConfigStore } from './stores/useConfigStore';

export type Locale = 'zh-CN' | 'en-US';
export type I18nKey = string;

type Dictionary = Record<string, string>;
const dictionaries: Partial<Record<Locale, Dictionary>> = {};
const pending = new Map<Locale, Promise<void>>();
const listeners = new Set<() => void>();

function notifyDictionaryChanged() {
  listeners.forEach((listener) => listener());
}

export function normalizeLocale(language?: string): Locale {
  const normalized = (language ?? '').trim().split('.')[0].replace(/_/g, '-').toLowerCase();
  if (normalized === 'en' || normalized.startsWith('en-')) return 'en-US';
  if (normalized === 'zh' || normalized.startsWith('zh-')) return 'zh-CN';
  return language?.trim() ? 'en-US' : 'zh-CN';
}

/** Load a locale from the external Tauri resource directory. */
export async function loadLocale(language?: string): Promise<void> {
  const locale = normalizeLocale(language);
  if (dictionaries[locale]) return;
  if (pending.has(locale)) return pending.get(locale)!;
  const request = readLocale(locale).finally(() => pending.delete(locale));
  pending.set(locale, request);
  return request;
}

async function readLocale(locale: Locale): Promise<void> {
  try {
    const dictionary = await invoke<Dictionary>('gui_load_locale', { locale });
    dictionaries[locale] = dictionary;
    notifyDictionaryChanged();
    return;
  } catch (error) {
    // Browser/Vite fallback keeps the UI usable outside the desktop shell.
    try {
      const response = await fetch(`/resources/language/${locale}.json`);
      if (response.ok) {
        dictionaries[locale] = (await response.json()) as Dictionary;
        notifyDictionaryChanged();
        return;
      }
    } catch {
      // The Tauri command error is logged below.
    }
    console.warn(`Unable to load GUI locale ${locale}`, error);
  }
}

export async function initializeI18n(language: string = 'zh-CN'): Promise<void> {
  // 先在后台发起所有词典请求（`loadLocale` 会对同一语言去重），只等需要显示的那一份。
  // `en-US`/`zh-CN` 是互为回退的词典，缺 key 时才用，不必挡住首屏——它们在后台继续加载。
  const wanted = loadLocale(language);
  void Promise.all([loadLocale('en-US'), loadLocale('zh-CN')]);
  await wanted;
}

/** For event handlers and non-React adapters; evaluated when called, never at module load. */
export function translateCurrent(key: I18nKey, params?: Record<string, string | number>): string {
  return translate(useConfigStore.getState().config?.language, key, params);
}

/** Static label tables keep keys; getters resolve them at read time after language changes.
 * Only explicit ui.text.* entries are translated. IDs and user-provided values are untouched.
 */
export function localizedLabels<T>(labels: T): T {
  if (!labels || typeof labels !== 'object') return labels;
  if ('$$typeof' in labels) return labels;
  if (!Array.isArray(labels) && Object.prototype.toString.call(labels) !== '[object Object]') return labels;
  const result = (Array.isArray(labels) ? [] : {}) as Record<string, unknown>;
  for (const [name, value] of Object.entries(labels)) {
    if (typeof value === 'string' && value.startsWith('ui.text.')) {
      Object.defineProperty(result, name, { enumerable: true, get: () => translateCurrent(value) });
    } else {
      result[name] = value && typeof value === 'object' ? localizedLabels(value) : value;
    }
  }
  return result as T;
}

export function translate(language: string | undefined, key: I18nKey, params: Record<string, string | number> = {}): string {
  const locale = normalizeLocale(language);
  const template = dictionaries[locale]?.[key] ?? dictionaries['en-US']?.[key] ?? dictionaries['zh-CN']?.[key] ?? key;
  return template.replace(/\{\{([^{}]+)\}\}|\{([^{}]+)\}/g, (match, doubleName: string | undefined, name: string | undefined) => {
    const parameter = doubleName ?? name!;
    return Object.prototype.hasOwnProperty.call(params, parameter) ? String(params[parameter]) : match;
  });
}

export function currentLocale(): Locale {
  return normalizeLocale(useConfigStore.getState().config?.language);
}

export function useI18n() {
  const language = useConfigStore((state) => state.config?.language);
  const [, forceUpdate] = useState(0);
  useEffect(() => {
    const listener = () => forceUpdate((value) => value + 1);
    listeners.add(listener);
    void loadLocale(language);
    return () => { listeners.delete(listener); };
  }, [language]);
  return {
    locale: normalizeLocale(language),
    t: (key: I18nKey, params?: Record<string, string | number>) => translate(language, key, params),
  };
}

