import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { createPortal } from 'react-dom';
import { UserRound, X, RefreshCw, ArrowLeft, Server, LogIn, UserPlus } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useUIStore } from '../../stores/useUIStore';
import { normalizeInvokeError } from '../../utils/errors';
import { formatAccountError } from '../../utils/accountErrors';
import { AccountPanel } from './AccountPanel';
import { notifyAccountChanged } from '../../utils/accountEvents';
import { EmailVerification, type EmailProof } from './EmailVerification';
import { validAccountEmail, validNewPassword } from '../../utils/accountValidation';

interface AccountStatus {
  logged_in: boolean;
  username: string | null;
  server: string | null;
  default_server: string;
  two_factor_required: boolean;
  registration_enabled: boolean;
}

interface Captcha {
  id: string;
  svg: string;
}

const inputStyle = {
  backgroundColor: 'color-mix(in srgb, var(--color-bg-canvas) 46%, transparent)',
  borderColor: 'var(--color-border)',
  color: 'var(--color-text-primary)',
};

/**
 * 连接手机 = 账号登录。电脑和手机用同一个账号登录同一台服务器,
 * 手机就能看到这台电脑上的会话,不需要扫码或配对。登录后显示账号面板。
 */
export function AccountDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const addToast = useUIStore((s) => s.addToast);

  const [loading, setLoading] = useState(true);
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const [registrationEnabled, setRegistrationEnabled] = useState(true);
  const [authMode, setAuthMode] = useState<'login' | 'register' | 'reset'>('login');
  const [email, setEmail] = useState('');
  const [emailProof, setEmailProof] = useState<EmailProof | null>(null);
  const [confirmPassword, setConfirmPassword] = useState('');
  const [showServerSettings, setShowServerSettings] = useState(false);
  const [server, setServer] = useState('');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [captcha, setCaptcha] = useState<Captcha | null>(null);
  const [captchaCode, setCaptchaCode] = useState('');
  const [needTotp, setNeedTotp] = useState(false);
  const [totpCode, setTotpCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [loginError, setLoginError] = useState('');
  const [captchaError, setCaptchaError] = useState('');
  const [captchaLoading, setCaptchaLoading] = useState(false);
  const [captchaResetRequired, setCaptchaResetRequired] = useState(false);
  const submitting = useRef(false);
  const captchaRequest = useRef(0);
  const mounted = useRef(true);
  const serverRef = useRef('');
  serverRef.current = server;

  // 账号被封禁:登录失败时弹窗说明解封时间和原因(后端把它放在 detail: until=<毫秒>|reason=<原因>)
  const [banned, setBanned] = useState<{ until: number | null; reason: string } | null>(null);

  const fail = useCallback(
    (error: unknown) => {
      if (!mounted.current) return;
      const n = normalizeInvokeError(error);
      if (n.code === 'gui.account.banned' || n.message_key === 'gui.account.err.accountBanned') {
        const m = /^until=(\d*)\|reason=([\s\S]*)$/.exec(n.detail ?? '');
        setBanned({ until: m && m[1] ? Number(m[1]) : null, reason: m?.[2] ?? '' });
        return;
      }
      const message = formatAccountError(error);
      setLoginError(message);
      addToast({ type: 'error', message });
    },
    [addToast],
  );

  const refreshCaptcha = useCallback(
    async (serverOverride?: string) => {
      const request = ++captchaRequest.current;
      setCaptcha(null);
      setCaptchaCode('');
      setCaptchaError('');
      setCaptchaLoading(true);
      try {
        const c = await invoke<Captcha>('account_captcha', {
          server: (serverOverride ?? serverRef.current).trim() || null,
        });
        if (mounted.current && request === captchaRequest.current) setCaptcha(c);
      } catch (error) {
        if (mounted.current && request === captchaRequest.current) {
          setCaptcha(null);
          setCaptchaError(formatAccountError(error));
        }
      } finally {
        if (mounted.current && request === captchaRequest.current) setCaptchaLoading(false);
      }
    },
    [],
  );

  const expired = useCallback(() => {
    setAccount(null);
    setNeedTotp(false);
    setLoginError(t('mobile.account.sessionExpired'));
    notifyAccountChanged();
    addToast({ type: 'error', message: t('mobile.account.sessionExpired') });
    void refreshCaptcha();
  }, [addToast, refreshCaptcha, t]);

  // 电脑端中继发现令牌被服务器撤销(设备被移除/被踢下线/改密码)后,后端已清凭据,这里回到登录表单。
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen('account-session-expired', () => expired())
      .then((fn) => {
        if (disposed) fn();
        else stop = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      stop?.();
    };
  }, [expired]);

  useEffect(() => {
    let disposed = false;
    mounted.current = true;
    invoke<AccountStatus>('account_status', { server: null })
      .then((acc) => {
        if (disposed) return;
        const srv = acc.server ?? acc.default_server;
        setAccount(acc.logged_in ? acc : null);
        setServer(srv);
        setRegistrationEnabled(acc.registration_enabled);
        if (!acc.logged_in) void refreshCaptcha(srv);
      })
      .catch((error) => {
        if (!disposed) fail(error);
      })
      .finally(() => {
        if (!disposed) setLoading(false);
      });
    return () => {
      disposed = true;
      mounted.current = false;
      ++captchaRequest.current;
    };
  }, [fail, refreshCaptcha]);

  const canSubmit = !busy && !!password && (authMode === 'login' || (
    validAccountEmail(email) && !!emailProof && validNewPassword(password) && password === confirmPassword
  )) && (authMode === 'reset' || (!captchaLoading && !!username.trim() && (!!captchaError || (!!captcha && !!captchaCode.trim()))));

  const changeMode = (mode: 'login' | 'register' | 'reset') => {
    if (busy || mode === authMode) return;
    setAuthMode(mode);
    setPassword(''); setConfirmPassword(''); setEmailProof(null); setLoginError('');
    setCaptchaResetRequired(false);
    if (mode !== 'reset') void refreshCaptcha();
  };

  const submit = async (kind: 'login' | 'register' | 'reset') => {
    if (!canSubmit || submitting.current) return;
    if (kind !== 'reset' && !captcha) { void refreshCaptcha(); return; }
    submitting.current = true;
    setLoginError('');
    setCaptchaResetRequired(false);
    setBusy(true);
    try {
      if (kind === 'reset') {
        await invoke('account_reset_password_email', { server: server.trim() || null, email, newPassword: password, ...emailProof });
        if (mounted.current) { setPassword(''); setConfirmPassword(''); setEmailProof(null); setAuthMode('login'); void refreshCaptcha(); addToast({ type: 'success', message: t('emailAuth.resetDone') }); }
        return;
      }
      const acc = await invoke<AccountStatus>(kind === 'login' ? 'account_login' : 'account_register', {
        server: server.trim() || null,
        username: username.trim(),
        password,
        email,
        ...emailProof,
        captchaId: captcha!.id,
        captchaCode: captchaCode.trim(),
      });
      if (!mounted.current) return;
      if (acc.two_factor_required) {
        // 密码已通过,验证码已作废;只需再输入两步验证码。
        setNeedTotp(true);
        setTotpCode('');
        return;
      }
      setPassword('');
      setCaptchaCode('');
      setAccount(acc);
      notifyAccountChanged();
      addToast({
        type: 'success',
        message: t(kind === 'register' ? 'mobile.account.registerSuccess' : 'mobile.account.success', {
          name: acc.username ?? '',
        }),
      });
    } catch (error) {
      fail(error);
      // 验证码一次性,任何失败后都换新的
      if (mounted.current && kind !== 'reset') {
        setCaptchaResetRequired(true);
        void refreshCaptcha();
      }
    } finally {
      submitting.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  const submitTotp = async () => {
    if (busy || submitting.current || totpCode.trim().length < 6) return;
    submitting.current = true;
    setLoginError('');
    setBusy(true);
    try {
      const acc = await invoke<AccountStatus>('account_login_2fa', {
        server: server.trim() || null,
        totpCode: totpCode.trim(),
      });
      if (!mounted.current) return;
      setPassword('');
      setNeedTotp(false);
      setTotpCode('');
      setAccount(acc);
      notifyAccountChanged();
      addToast({ type: 'success', message: t('mobile.account.success', { name: acc.username ?? '' }) });
    } catch (error) {
      fail(error);
      // 挑战过期(或已丢失):回到密码步骤重来
      if (mounted.current && normalizeInvokeError(error).message_key === 'gui.account.err.challengeExpired') {
        setNeedTotp(false);
        void refreshCaptcha();
      }
    } finally {
      submitting.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  const cancelTotp = () => {
    void invoke('account_cancel_2fa').catch(fail);
    setLoginError('');
    setNeedTotp(false);
    setPassword('');
    void refreshCaptcha();
  };

  const loggedOut = () => {
    setAccount(null);
    setNeedTotp(false);
    void refreshCaptcha();
  };

  const fields = [
    { key: 'server', label: t('mobile.server'), value: server, set: setServer, type: 'text', ac: 'off', ph: t('mobile.serverPlaceholder') },
    { key: 'username', label: t('mobile.account.username'), value: username, set: setUsername, type: 'text', ac: 'username', ph: '' },
    { key: 'password', label: t(authMode === 'login' ? 'mobile.account.password' : 'mobile.account.newPassword'), value: password, set: setPassword, type: 'password', ac: authMode === 'login' ? 'current-password' : 'new-password', ph: '' },
  ];

  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter') void submit(authMode);
    if (e.key === 'Escape') onClose();
  };

  // 已登录的账号面板里没有输入框可以接 Esc：在这里统一处理。子页自己会先吞掉 Esc 回到上一级（AccountPanel），
  // 走到这里说明已经在首页，关闭窗口；封禁提示弹出时不抢它。
  useEffect(() => {
    if (!account || banned) return;
    const onEsc = (e: KeyboardEvent) => { if (e.key === 'Escape') onClose(); };
    window.addEventListener('keydown', onEsc);
    return () => window.removeEventListener('keydown', onEsc);
  }, [account, banned, onClose]);

  const banDialog = banned
    ? createPortal(
        <div
          className="fixed inset-0 flex items-center justify-center p-4 modal-overlay"
          style={{ zIndex: 10002 }}
          onClick={() => setBanned(null)}
        >
          <div
            className="glass-panel rounded-xl p-5 max-w-sm w-full"
            style={{ color: 'var(--color-text-primary)' }}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="text-base font-semibold mb-2">{t('gui.account.err.accountBanned')}</div>
            <div className="text-sm whitespace-pre-line" style={{ color: 'var(--color-text-secondary)' }}>
              {banned.until == null
                ? t('mobile.account.bannedForever')
                : t('mobile.account.bannedUntil', { time: new Date(banned.until).toLocaleString() })}
              {banned.reason ? `\n${t('mobile.account.bannedReason', { reason: banned.reason })}` : ''}
            </div>
            <div className="mt-4 text-right">
              <button onClick={() => setBanned(null)} className="glass-button px-3 py-1.5 rounded-lg text-sm">
                {t('mobile.account.bannedOk')}
              </button>
            </div>
          </div>
        </div>,
        document.body,
      )
    : null;

  const main = createPortal(
    <div
      className="fixed inset-0 flex items-stretch justify-stretch p-0 modal-overlay account-workspace-overlay"
      style={{ zIndex: 10001 }}
      onClick={(e) => e.target === e.currentTarget && onClose()}
    >
      <div
        className="account-workspace"
        role="dialog"
        aria-modal="true"
        aria-label={t('mobile.title')}
      >
        <header className="account-workspace-header">
          <div className="account-workspace-brand"><UserRound size={19} /><h3>{t('mobile.title')}</h3></div>
          <button onClick={onClose} className="account-close" aria-label={t('mobile.close')} title={t('mobile.close')}><X size={19} /></button>
        </header>
        <main className="account-workspace-body">
        {(loginError || captchaError) && !account && (
          <div role="alert" aria-live="assertive" className="mb-4 rounded-md border px-3 py-2 text-sm" style={{ color: 'var(--color-danger, #ef4444)', borderColor: 'var(--color-danger, #ef4444)' }}>
            {loginError && <p>{loginError}</p>}
            {captchaError && <p>{captchaError}</p>}
            {captchaError && !busy && !captchaLoading && authMode !== 'reset' && <button type="button" className="mt-2 underline" onClick={() => void refreshCaptcha()}>{t('mobile.account.captchaRefresh')}</button>}
          </div>
        )}
        {loading && <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>…</p>}

        {!loading && account && (
          <>
            <AccountPanel
              username={account.username ?? ''}
              server={account.server ?? ''}
              onLoggedOut={loggedOut}
              onExpired={expired}
            />
          </>
        )}

        {!loading && !account && needTotp && (
          <section className="account-auth-layout">
          <div className="account-auth-aside"><span className="account-kicker">PoemAI</span><h2>{t('mobile.account.twoFactor')}</h2><p>{t('mobile.account.twoFactorPrompt')}</p></div>
          <div className="account-auth-form space-y-4">
            <button className="account-back" onClick={cancelTotp} disabled={busy}><ArrowLeft size={15} />{t('mobile.account.cancel')}</button>
            <p className="text-sm" style={{ color: 'var(--color-text-secondary)' }}>
              {t('mobile.account.twoFactorPrompt')}
            </p>
            <label className="block text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {t('mobile.account.twoFactorCode')}
              <input
                value={totpCode}
                onChange={(e) => setTotpCode(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') void submitTotp();
                  if (e.key === 'Escape') onClose();
                }}
                inputMode="numeric"
                autoComplete="one-time-code"
                spellCheck={false}
                autoFocus
                className="mt-1 w-full rounded-lg border px-3 py-2 text-sm outline-none"
                style={inputStyle}
              />
            </label>
            <div className="flex gap-2">
              <button
                onClick={() => void submitTotp()}
                disabled={busy || totpCode.trim().length < 6}
                className="flex-1 px-4 py-2 rounded-lg transition-all disabled:opacity-60"
                style={{ backgroundColor: 'var(--color-accent)', color: 'white' }}
              >
                {busy ? '…' : t('mobile.account.login')}
              </button>
              <button
                onClick={cancelTotp}
                disabled={busy}
                className="glass-button flex-1 px-4 py-2 rounded-lg disabled:opacity-60"
              >
                {t('mobile.account.cancel')}
              </button>
            </div>
          </div></section>
        )}

        {!loading && !account && !needTotp && (
          showServerSettings ? <section className="account-auth-layout">
            <div className="account-auth-aside"><span className="account-kicker">PoemAI</span><h2>{t('mobile.server')}</h2><p>{t('mobile.account.hint')}</p></div>
            <div className="account-auth-form space-y-4">
              <button className="account-back" onClick={() => setShowServerSettings(false)}><ArrowLeft size={15} />{t('mobile.account.login')}</button>
              <label className="block text-xs" style={{ color: 'var(--color-text-secondary)' }}>{t('mobile.server')}<input value={server} type="text" autoComplete="off" onChange={(e) => setServer(e.target.value)} onBlur={() => void refreshCaptcha()} placeholder={t('mobile.serverPlaceholder')} spellCheck={false} className="mt-1 w-full rounded-lg border px-3 py-2 text-sm outline-none" style={inputStyle} /></label>
              <button className="account-primary-button" onClick={() => { setShowServerSettings(false); void refreshCaptcha(); }}>{t('mobile.account.login')}</button>
            </div>
          </section> : <section className="account-auth-layout">
          <div className="account-auth-aside"><span className="account-kicker">PoemAI</span><h2>{t(authMode === 'reset' ? 'emailAuth.reset' : authMode === 'register' ? 'mobile.account.register' : 'mobile.account.login')}</h2><p>{t(authMode === 'reset' ? 'emailAuth.resetHint' : 'mobile.account.hint')}</p><div className="account-server-summary"><Server size={15} /><span>Poem</span><button type="button" onClick={() => setShowServerSettings(true)}>{t('mobile.server')}</button></div></div>
          <div className="account-auth-form space-y-4">
            <div className="account-auth-tabs" role="tablist"><button type="button" disabled={busy} role="tab" aria-selected={authMode === 'login'} className={authMode === 'login' ? 'active' : ''} onClick={() => changeMode('login')}><LogIn size={15} />{t('mobile.account.login')}</button>{registrationEnabled && <button type="button" disabled={busy} role="tab" aria-selected={authMode === 'register'} className={authMode === 'register' ? 'active' : ''} onClick={() => changeMode('register')}><UserPlus size={15} />{t('mobile.account.register')}</button>}</div>
            {authMode !== 'login' && <>
              <label className="block text-xs">{t('mobile.account.email')}<input type="email" autoComplete="email" disabled={busy} value={email} onChange={e => setEmail(e.target.value.slice(0, 128))} className="mt-1 w-full rounded-lg border px-3 py-2 text-sm outline-none" style={inputStyle} /></label>
              <EmailVerification key={authMode} server={server} purpose={authMode === 'register' ? 'register' : 'reset-password'} email={email} disabled={busy || !validAccountEmail(email)} onProof={setEmailProof} />
              {authMode === 'reset' && <p className="text-xs">{t('emailAuth.resetHint')}</p>}
            </>}
            {fields.filter(f => f.key !== 'server' && (authMode !== 'reset' || f.key !== 'username')).map((f) => (
              <label key={f.key} className="block text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {f.label}
                <input
                  value={f.value}
                  disabled={busy}
                  type={f.type}
                  autoComplete={f.ac}
                  onChange={(e) => f.set(e.target.value)}
                  onBlur={f.key === 'server' ? () => void refreshCaptcha() : undefined}
                  onKeyDown={onKey}
                  placeholder={f.ph}
                  spellCheck={false}
                  autoFocus={f.key === 'username'}
                  className="mt-1 w-full rounded-lg border px-3 py-2 text-sm outline-none"
                  style={inputStyle}
                />
              </label>
            ))}
            {authMode !== 'login' && <label className="block text-xs">{t('mobile.account.newPasswordRepeat')}<input type="password" autoComplete="new-password" value={confirmPassword} disabled={busy} onChange={e => setConfirmPassword(e.target.value)} className="mt-1 w-full rounded-lg border px-3 py-2 text-sm outline-none" style={inputStyle} /></label>}
            {authMode !== 'login' && <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{t('emailAuth.passwordRules')}</p>}
            {authMode !== 'login' && confirmPassword && password !== confirmPassword && <p role="status" className="text-xs">{t('mobile.account.passwordMismatch')}</p>}
            {authMode !== 'reset' && <div className="block text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {t('mobile.account.captcha')}
              <div className="mt-1 flex items-center gap-2">
                <input
                  value={captchaCode}
                  onChange={(e) => setCaptchaCode(e.target.value)}
                  disabled={busy || captchaLoading || !captcha}
                  onKeyDown={onKey}
                  autoComplete="off"
                  spellCheck={false}
                  maxLength={8}
                  className="flex-1 min-w-0 rounded-lg border px-3 py-2 text-sm outline-none"
                  style={inputStyle}
                />
                <button
                  type="button"
                  onClick={() => void refreshCaptcha()}
                  disabled={busy || captchaLoading}
                  className="h-10 w-28 rounded-lg border overflow-hidden flex items-center justify-center bg-white"
                  style={{ borderColor: 'var(--color-border)' }}
                  title={t('mobile.account.captchaRefresh')}
                  aria-label={t('mobile.account.captchaRefresh')}
                >
                  {captcha ? (
                    <img
                      src={'data:image/svg+xml;utf8,' + encodeURIComponent(captcha.svg)}
                      alt={t('mobile.account.captcha')}
                      className="h-full w-full object-contain"
                    />
                  ) : (
                    <RefreshCw className={`w-4 h-4 text-gray-500${captchaLoading ? ' animate-spin' : ''}`} />
                  )}
                </button>
              </div>
              {captchaLoading && <p role="status" className="mt-1">{t('common.loading')}</p>}
              {!captchaLoading && captchaResetRequired && captcha && <p role="status" className="mt-1">{t('mobile.account.captchaRefreshRequired')}</p>}
            </div>}
            <div className="flex gap-2">
              <button
                onClick={() => void submit(authMode)}
                disabled={!canSubmit}
                className="flex-1 px-4 py-2 rounded-lg transition-all disabled:opacity-60"
                style={{ backgroundColor: 'var(--color-accent)', color: 'white' }}
              >
                {busy ? '…' : t(authMode === 'reset' ? 'emailAuth.reset' : authMode === 'login' ? 'mobile.account.login' : 'mobile.account.register')}
              </button>
            </div>
            {authMode === 'login' && <button type="button" className="text-xs" disabled={busy} onClick={() => changeMode('reset')}>{t('emailAuth.forgot')}</button>}
          </div></section>
        )}
        </main>
      </div>
    </div>,
    document.body,
  );
  return (
    <>
      {main}
      {banDialog}
    </>
  );
}

/** 旧导出名,保持兼容。 */
export const MobilePairDialog = AccountDialog;
