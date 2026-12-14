import { translateCurrent } from "./i18n";
import { AppErrorBoundary, reportUiError } from './components/common/AppErrorBoundary';
import React from 'react';
import ReactDOM from 'react-dom/client';
import App from './App';
import './index.css';
import { initializeI18n } from './i18n';
import { invoke } from '@tauri-apps/api/core';
import { applyTheme } from './utils/theme';

async function bootstrap() {
  // 词典和主题互不依赖，同时发出而不是排队：首次渲染等两者中较慢的一个，而不是相加。
  // 主题必须在 React 绘制之前应用，否则会先以深色回退渲染再切换，造成每次启动的闪烁。
  const themeReady = invoke<{config?: {theme?: string}}>('get_settings_config', { workingDirectory: null })
    .then(snapshot => applyTheme(snapshot.config?.theme))
    .catch(error => console.warn('[theme] persisted theme could not be read before paint', error));
  await Promise.all([initializeI18n(), themeReady]);
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <AppErrorBoundary><App /></AppErrorBoundary>
    </React.StrictMode>,
  );
}

window.addEventListener('error', event => reportUiError(event.error?.stack || event.message));
window.addEventListener('unhandledrejection', event => reportUiError(String(event.reason?.stack || event.reason)));
void bootstrap().catch(error => { reportUiError(String(error)); const root=document.getElementById('root'); if(root) root.textContent=translateCurrent("ui.text.0921c4b26576")+String(error); });
