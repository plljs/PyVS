import { createRoot } from 'react-dom/client';
import { StrictMode } from 'react';
import { AccountDialog } from './src/components/common/MobilePairDialog';
import { initializeI18n } from './src/i18n';
import { useConfigStore } from './src/stores/useConfigStore';
import chinese from './src/locales/zh-CN.json';
import './src/index.css';

const scenario = new URLSearchParams(location.search).get('scenario');
const timeout = { code: 'gui.account.api_error', message_key: 'gui.account.failed', params: {}, detail: '请求超时', retryable: false, source: null, provider_code: null };
const status = { logged_in: false, username: null, server: 'http://fixture.invalid', default_server: 'http://fixture.invalid', two_factor_required: false, registration_enabled: true };
const fixture = { requests: [] as { command: string; args: any }[], mailCount: 0, emailExpiresIn: 600, emailRetryAfter: 60, mailError: null as unknown, calls: [] as string[], captchaFails: false, rejectLogin: (_: unknown) => {}, resolveLogin: (_: unknown) => {}, captchaCount: 0 };
(window as any).accountTest = fixture;
(window as any).__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
(window as any).__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  invoke: async (command: string, args: any) => {
    fixture.calls.push(command); fixture.requests.push({ command, args });
    if (command === 'gui_load_locale') return scenario === 'legacy-locale' ? { ...chinese, 'gui.account.failed': '账号操作失败' } : chinese;
    if (command.startsWith('plugin:event')) return 1;
    if (command === 'account_status') {
      if (scenario === 'status-error') throw timeout;
      return scenario === 'security' || scenario === 'bind-email' ? { ...status, logged_in: true, username: 'fixture-user' } : status;
    }
    if (command === 'account_captcha') {
      if (scenario === 'server-error') throw { code: 'gui.account.server_error', message_key: 'gui.account.serverError', detail: 'HTTP 500: Internal error' };
      if (scenario === 'captcha-error' || fixture.captchaFails) throw { ...timeout, detail: '验证码请求超时' };
      return { id: `c${++fixture.captchaCount}`, svg: '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="44"><text x="12" y="28">TEST</text></svg>' };
    }
    if (command === 'account_send_email_code') {
      if (fixture.mailError) throw fixture.mailError;
      return { challengeId: (++fixture.mailCount).toString(16).padStart(48, '0'), retryAfter: fixture.emailRetryAfter, expiresIn: fixture.emailExpiresIn };
    }
    if (command === 'account_reset_password_email') { if (scenario === 'reset-error') throw { ...timeout, message_key: 'emailAuth.invalidCode', detail: '' }; return {}; }
    if (command === 'account_login' || command === 'account_register') {
      if (scenario === '2fa') return { ...status, two_factor_required: true };
      return new Promise((resolve, reject) => { fixture.resolveLogin = resolve; fixture.rejectLogin = reject; });
    }
    if (command === 'account_login_2fa') throw timeout;
    if (command === 'account_profile') return { username: 'fixture-user', nickname: 'Fixture User', avatar: null, phone: null, email: scenario === 'security' ? 'alice@example.com' : null, emailVerified: scenario === 'security', totpEnabled: false, createdAt: null, lastLoginAt: null, deviceId: 'fixture' };
    if (command === 'account_2fa_setup') return { secret: 'fixture-test-only', otpauthUrl: 'otpauth://fixture' };
    if (command === 'account_2fa_enable' || command === 'account_2fa_disable' || command === 'account_change_password') return {};
    if (command === 'account_devices') return { devices: [] };
    return null;
  },
};
useConfigStore.setState({ config: { language: 'zh-CN' } as any });
await initializeI18n('zh-CN');
// Deliberately omit the global ToastContainer: the dialog must show its own errors.
createRoot(document.getElementById('root')!).render(<StrictMode><AccountDialog onClose={() => {}} /></StrictMode>);
