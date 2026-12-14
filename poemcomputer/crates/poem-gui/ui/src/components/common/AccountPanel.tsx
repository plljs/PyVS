import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { LogOut, Copy, Trash2, Camera, ChevronRight, ChevronLeft, UserRound, ShieldCheck, Mail, KeyRound, Smartphone, MonitorSmartphone, RefreshCw } from 'lucide-react';
import { useI18n } from '../../i18n';
import { useUIStore } from '../../stores/useUIStore';
import { formatInvokeError, normalizeInvokeError } from '../../utils/errors';
import { notifyAccountChanged } from '../../utils/accountEvents';
import { EmailVerification, type EmailProof } from './EmailVerification';
import { validAccountEmail, validNewPassword } from '../../utils/accountValidation';

export interface Profile {
  username: string;
  nickname: string | null;
  avatar: string | null;
  phone: string | null;
  email: string | null;
  emailVerified: boolean;
  totpEnabled: boolean;
  createdAt: number | null;
  lastLoginAt: number | null;
  deviceId: string | null;
}

interface DeviceItem {
  id: number;
  name: string;
  platform: string;
  ip: string | null;
  lastLoginAt: number | null;
  lastSeenAt: number | null;
  createdAt: number | null;
  current: boolean;
}

interface TwoFactorSetup {
  secret: string;
  otpauthUrl: string;
}

const AVATAR_MAX_SIDE = 256;
const AVATAR_MAX_BYTES = 256 * 1024;

export function isSessionExpired(error: unknown): boolean {
  return normalizeInvokeError(error).code === 'gui.account.session_expired';
}

/** 把本地图片缩到 ≤256×256,压成 WebP/JPEG 且 ≤256KB,返回 data URL。 */
export async function fileToAvatarDataUrl(file: File): Promise<string> {
  const bitmap = await createImageBitmap(file);
  const scale = Math.min(1, AVATAR_MAX_SIDE / Math.max(bitmap.width, bitmap.height));
  const w = Math.max(1, Math.round(bitmap.width * scale));
  const h = Math.max(1, Math.round(bitmap.height * scale));
  const canvas = document.createElement('canvas');
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('canvas unavailable');
  ctx.fillStyle = '#ffffff';
  ctx.fillRect(0, 0, w, h);
  ctx.drawImage(bitmap, 0, 0, w, h);
  bitmap.close?.();
  for (const type of ['image/webp', 'image/jpeg']) {
    for (const q of [0.9, 0.8, 0.7, 0.55, 0.4]) {
      const url = canvas.toDataURL(type, q);
      if (!url.startsWith(`data:${type}`)) break; // 浏览器不支持该编码,换下一种
      if (Math.floor(((url.length - url.indexOf(',') - 1) * 3) / 4) <= AVATAR_MAX_BYTES) return url;
    }
  }
  throw new Error('avatar too large');
}

interface ModelSyncStatus {
  state: string;
  lastSyncAt: number | null;
  profileCount: number;
  message: string | null;
}

function fmtTime(ms: number | null | undefined): string {
  return ms ? new Date(ms).toLocaleString() : '-';
}

const inputStyle = {
  backgroundColor: 'color-mix(in srgb, var(--color-bg-canvas) 46%, transparent)',
  borderColor: 'var(--color-border)',
  color: 'var(--color-text-primary)',
};

/** 账号面板的层级：首页 → 用户信息 / 账号安全（→ 邮箱 / 密码 / 两步验证）/ 模型同步 / 登录设备，与手机端一致。 */
export type AccountPage = 'home' | 'profile' | 'security' | 'email' | 'password' | 'twofactor' | 'sync' | 'devices';

/** 返回上一级：三个安全子页回到「账号安全」，其余回首页。 */
export function parentPage(page: AccountPage): AccountPage | null {
  switch (page) {
    case 'home': return null;
    case 'email':
    case 'password':
    case 'twofactor': return 'security';
    default: return 'home';
  }
}

function NavRow({ icon, title, hint, value, onClick, danger, disabled }: {
  icon: React.ReactNode; title: string; hint?: string; value?: string; onClick: () => void; danger?: boolean; disabled?: boolean;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      className="account-nav-row"
      style={danger ? { color: 'var(--color-danger)' } : undefined}
    >
      <span className="account-nav-icon">{icon}</span>
      <span className="account-nav-copy">
        <strong>{title}</strong>
        {hint && <small>{hint}</small>}
      </span>
      {value && <span className="account-nav-value">{value}</span>}
      {!danger && <ChevronRight size={16} className="account-nav-chevron" />}
    </button>
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section
      className="space-y-3 rounded-xl border p-4"
      style={{ borderColor: 'var(--color-border)', backgroundColor: 'color-mix(in srgb, var(--color-bg-canvas) 30%, transparent)' }}
    >
      <h4 className="text-sm font-semibold" style={{ color: 'var(--color-text-primary)' }}>{title}</h4>
      {children}
    </section>
  );
}

/**
 * 已登录账号面板:资料(头像/昵称/手机/邮箱)、改密码、两步验证、登录设备、退出登录。
 * 任何接口返回令牌失效时调用 onExpired(后端已清本地凭据)。
 */
export function AccountPanel({
  username,
  server,
  onLoggedOut,
  onExpired,
}: {
  username: string;
  server: string;
  onLoggedOut: () => void;
  onExpired: () => void;
}) {
  const { t } = useI18n();
  const addToast = useUIStore((s) => s.addToast);
  const mounted = useRef(true);
  const fileInput = useRef<HTMLInputElement>(null);

  const [profile, setProfile] = useState<Profile | null>(null);
  const [nickname, setNickname] = useState('');
  const [phone, setPhone] = useState('');
  const [email, setEmail] = useState('');
  const [avatar, setAvatar] = useState<string | null>(null);
  const [devices, setDevices] = useState<DeviceItem[]>([]);
  const [busy, setBusy] = useState(false);
  const [sync, setSync] = useState<ModelSyncStatus | null>(null);

  const [oldPw, setOldPw] = useState('');
  const [newPw, setNewPw] = useState('');
  const [newPw2, setNewPw2] = useState('');

  const [setup, setSetup] = useState<TwoFactorSetup | null>(null);
  const [totpCode, setTotpCode] = useState('');
  const [emailProof, setEmailProof] = useState<EmailProof | null>(null);
  const [oldEmailProof, setOldEmailProof] = useState<EmailProof | null>(null);
  const [passwordProof, setPasswordProof] = useState<EmailProof | null>(null);
  const [totpProof, setTotpProof] = useState<EmailProof | null>(null);
  const [emailEpoch, setEmailEpoch] = useState(0);
  const [page, setPage] = useState<AccountPage>('home');

  const handle = useCallback(
    (error: unknown) => {
      if (isSessionExpired(error)) {
        onExpired();
        return;
      }
      addToast({ type: 'error', message: formatInvokeError(error) });
    },
    [addToast, onExpired],
  );

  const applyProfile = useCallback((p: Profile) => {
    setProfile(p);
    setNickname(p.nickname ?? '');
    setPhone(p.phone ?? '');
    setEmail(p.email ?? '');
    setAvatar(p.avatar ?? null);
  }, []);

  const loadDevices = useCallback(async () => {
    try {
      const res = await invoke<{ devices: DeviceItem[] }>('account_devices');
      if (mounted.current) setDevices(res.devices ?? []);
    } catch (error) {
      if (mounted.current) handle(error);
    }
  }, [handle]);

  useEffect(() => {
    mounted.current = true;
    invoke<Profile>('account_profile')
      .then((p) => mounted.current && applyProfile(p))
      .catch((error) => mounted.current && handle(error));
    void loadDevices();
    invoke<ModelSyncStatus>('account_sync_status')
      .then((st) => mounted.current && setSync(st))
      .catch(() => undefined);
    return () => {
      mounted.current = false;
    };
  }, [applyProfile, handle, loadDevices]);

  const run = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await fn();
    } catch (error) {
      handle(error);
    } finally {
      if (mounted.current) setBusy(false);
    }
  };

  const pickAvatar = (file: File | undefined) => {
    if (!file) return;
    void run(async () => {
      try {
        setAvatar(await fileToAvatarDataUrl(file));
      } catch {
        addToast({ type: 'error', message: t('mobile.account.avatarFailed') });
      }
    });
  };

  const saveProfile = () =>
    run(async () => {
      const p = await invoke<Profile>('account_update_profile', {
        fields: { nickname, phone, avatar },
      });
      applyProfile(p);
      notifyAccountChanged();
      addToast({ type: 'success', message: t('mobile.account.profileSaved') });
    });

  const changePassword = () => {
    if (!oldPw || !validNewPassword(newPw) || !passwordProof || !profile?.emailVerified) return;
    if (newPw !== newPw2) {
      addToast({ type: 'error', message: t('mobile.account.passwordMismatch') });
      return;
    }
    void run(async () => {
      await invoke('account_change_password', { oldPassword: oldPw, newPassword: newPw, ...passwordProof });
      setEmailEpoch(v => v + 1);
      setOldPw('');
      setNewPw('');
      setNewPw2('');
      addToast({ type: 'success', message: t('mobile.account.passwordChanged') });
      await loadDevices();
    });
  };

  const startSetup = () =>
    run(async () => {
      setSetup(await invoke<TwoFactorSetup>('account_2fa_setup'));
      setTotpCode('');
    });

  const enable2fa = () =>
    run(async () => {
      await invoke('account_2fa_enable', { code: totpCode, ...totpProof });
      setEmailEpoch(v => v + 1);
      setSetup(null);
      setTotpCode('');
      setProfile((p) => (p ? { ...p, totpEnabled: true } : p));
      addToast({ type: 'success', message: t('mobile.account.twoFactorEnabled') });
    });

  const disable2fa = () =>
    run(async () => {
      await invoke('account_2fa_disable', { code: totpCode, ...totpProof });
      setEmailEpoch(v => v + 1);
      setTotpCode('');
      setProfile((p) => (p ? { ...p, totpEnabled: false } : p));
      addToast({ type: 'success', message: t('mobile.account.twoFactorDisabled') });
    });

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      addToast({ type: 'success', message: t('mobile.account.copied') });
    } catch {
      addToast({ type: 'error', message: t('mobile.account.copyFailed') });
    }
  };

  const removeDevice = (id: number) =>
    run(async () => {
      await invoke('account_remove_device', { id });
      await loadDevices();
    });

  const syncModels = () =>
    run(async () => {
      const st = await invoke<ModelSyncStatus>('account_sync_models');
      setSync(st);
      if (st.state === 'ok') addToast({ type: 'success', message: t('mobile.account.modelSyncDone') });
    });

  const syncText = (() => {
    if (!sync || sync.state === 'idle') return t('mobile.account.modelSyncNever');
    if (sync.state === 'needs_relogin') return t('mobile.account.modelSyncRelogin');
    if (sync.state === 'error') return t('mobile.account.modelSyncError', { message: sync.message ?? '' });
    if (sync.state === 'ok')
      return t('mobile.account.modelSyncOk', { count: sync.profileCount, time: fmtTime(sync.lastSyncAt) });
    return '-';
  })();

  const logout = () =>
    run(async () => {
      await invoke('account_logout');
      addToast({ type: 'success', message: t('mobile.account.loggedOut') });
      notifyAccountChanged();
      onLoggedOut();
    });

  const field = (label: string, value: string, set: (v: string) => void, ph = '', type = 'text') => (
    <label className="block text-xs" style={{ color: 'var(--color-text-secondary)' }}>
      {label}
      <input
        value={value}
        type={type}
        onChange={(e) => set(e.target.value)}
        placeholder={ph}
        spellCheck={false}
        autoComplete="off"
        className="mt-1 w-full rounded-lg border px-3 py-2 text-sm outline-none"
        style={inputStyle}
      />
    </label>
  );

  const dirty =
    !!profile &&
    (nickname !== (profile.nickname ?? '') ||
      phone !== (profile.phone ?? '') ||
      avatar !== (profile.avatar ?? null));
  const displayName = nickname.trim() || profile?.nickname || username;

  const btn = 'glass-button px-3 py-1.5 rounded-lg text-sm disabled:opacity-60';

  // 换页时清掉敏感的临时输入（旧/新密码、验证码、未完成的两步验证绑定），不带到下一页
  const go = (target: AccountPage) => {
    if (busy || target === page) return;
    setOldPw(''); setNewPw(''); setNewPw2(''); setTotpCode(''); setSetup(null);
    setPasswordProof(null); setTotpProof(null); setEmailProof(null); setOldEmailProof(null);
    setEmailEpoch((v) => v + 1);
    setPage(target);
  };
  const back = () => {
    const parent = parentPage(page);
    if (parent) go(parent);
  };
  // 子页里按 Esc 先返回上一级，只有在首页才交给外层关闭窗口
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || page === 'home' || busy) return;
      e.stopPropagation();
      const parent = parentPage(page);
      if (parent) go(parent);
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });

  const pageTitle: Record<AccountPage, string> = {
    home: t('mobile.title'),
    profile: t('mobile.account.userInfo'),
    security: t('mobile.account.security'),
    email: t('mobile.account.email'),
    password: t('mobile.account.changePassword'),
    twofactor: t('mobile.account.twoFactor'),
    sync: t('mobile.account.modelSync'),
    devices: t('mobile.account.devices'),
  };

  return (
    <div className="space-y-5">
      {page !== 'home' && (
        <div className="account-page-bar">
          <button type="button" className="account-back" onClick={back} disabled={busy}>
            <ChevronLeft size={16} />{pageTitle[parentPage(page) ?? 'home']}
          </button>
          <h4>{pageTitle[page]}</h4>
        </div>
      )}

      {page === 'home' && (
        <>
          <p className="text-xs text-center" style={{ color: 'var(--color-text-secondary)' }}>{t('mobile.connectedHint')}</p>
          <div className="flex flex-col items-center gap-2 text-center">
            <div className="h-20 w-20 shrink-0 overflow-hidden rounded-full border flex items-center justify-center" style={{ borderColor: 'var(--color-border)' }}>
              {avatar ? <img src={avatar} alt="" className="h-full w-full object-cover" /> : <UserRound className="h-8 w-8" style={{ color: 'var(--color-text-secondary)' }} />}
            </div>
            <div className="min-w-0 max-w-full">
              <p className="text-base font-semibold truncate" style={{ color: 'var(--color-text-primary)' }}>{displayName}</p>
              <p className="text-xs truncate" style={{ color: 'var(--color-text-secondary)' }}>@{username}</p>
              <p className="text-xs truncate" style={{ color: 'var(--color-text-secondary)' }}>{server}</p>
            </div>
          </div>
          <div className="account-nav-group">
            <NavRow icon={<UserRound size={18} />} title={t('mobile.account.userInfo')} hint={t('mobile.account.userInfoHint')} onClick={() => go('profile')} />
            <NavRow icon={<ShieldCheck size={18} />} title={t('mobile.account.security')} hint={t('mobile.account.securityHint')} onClick={() => go('security')} />
            <NavRow icon={<RefreshCw size={18} />} title={t('mobile.account.modelSync')} hint={syncText} onClick={() => go('sync')} />
            <NavRow icon={<MonitorSmartphone size={18} />} title={t('mobile.account.devices')} hint={t('mobile.account.devicesHint')} value={devices.length ? String(devices.length) : undefined} onClick={() => go('devices')} />
          </div>
          <div className="account-nav-group">
            <NavRow danger icon={<LogOut size={18} />} title={t('mobile.account.logout')} hint={t('mobile.account.logoutHint')} disabled={busy} onClick={() => void logout()} />
          </div>
        </>
      )}

      {page === 'security' && (
        <div className="account-nav-group">
          <NavRow icon={<Mail size={18} />} title={t('mobile.account.email')} hint={t(profile?.emailVerified ? 'emailAuth.verified' : 'emailAuth.unverified')} onClick={() => go('email')} />
          <NavRow icon={<KeyRound size={18} />} title={t('mobile.account.changePassword')} hint={t('mobile.account.passwordHint')} onClick={() => go('password')} />
          <NavRow icon={<Smartphone size={18} />} title={t('mobile.account.twoFactor')} hint={t(profile?.totpEnabled ? 'mobile.account.statusOn' : 'mobile.account.statusOff')} onClick={() => go('twofactor')} />
        </div>
      )}

      {page === 'profile' && (
        <>
          <div className="flex flex-col items-center gap-2 text-center">
            <button
              type="button"
              onClick={() => fileInput.current?.click()}
              className="group relative h-20 w-20 shrink-0 overflow-hidden rounded-full border flex items-center justify-center"
              style={{ borderColor: 'var(--color-border)' }}
              aria-label={t('mobile.account.avatarChange')}
              title={t('mobile.account.avatarChange')}
            >
              {avatar ? <img src={avatar} alt="" className="h-full w-full object-cover" /> : <Camera className="h-7 w-7" style={{ color: 'var(--color-text-secondary)' }} />}
              <span className="absolute inset-x-0 bottom-0 flex justify-center bg-black/45 py-0.5 opacity-0 transition-opacity group-hover:opacity-100"><Camera className="h-3.5 w-3.5 text-white" /></span>
            </button>
            <input ref={fileInput} type="file" accept="image/*" className="hidden" onChange={(e) => { pickAvatar(e.target.files?.[0]); e.target.value = ''; }} />
          </div>
          <Section title={t('mobile.account.profile')}>
            {field(t('mobile.account.nickname'), nickname, setNickname)}
            {field(t('mobile.account.phone'), phone, setPhone, '+8613800000000')}
            <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
              {t('mobile.account.createdAt')}: {fmtTime(profile?.createdAt)} · {t('mobile.account.lastLoginAt')}: {fmtTime(profile?.lastLoginAt)}
            </p>
            <div className="flex gap-2">
              <button onClick={() => void saveProfile()} disabled={busy || !profile || !dirty} className={btn}>{t('mobile.account.save')}</button>
              {avatar && <button onClick={() => setAvatar(null)} disabled={busy} className={btn}>{t('mobile.account.avatarRemove')}</button>}
            </div>
          </Section>
        </>
      )}

      {page === 'email' && (
        <Section title={t('mobile.account.email')}>
          {field(t('mobile.account.email'), email, setEmail, 'name@example.com', 'email')}
          <p className="text-xs">{t(profile?.emailVerified ? 'emailAuth.verified' : 'emailAuth.unverified')}</p>
          <EmailVerification key={`bind:${emailEpoch}`} purpose="bind-email" email={email} disabled={busy || !validAccountEmail(email)} onProof={setEmailProof} onError={handle} />
          {profile?.emailVerified && email.trim().toLowerCase() !== profile.email && <EmailVerification key={`old:${emailEpoch}`} purpose="change-email" label={t('emailAuth.oldCode')} disabled={busy} onProof={setOldEmailProof} onError={handle} />}
          <button type="button" className={btn} disabled={busy || !emailProof || (!!profile?.emailVerified && email.trim().toLowerCase() !== profile.email && !oldEmailProof)} onClick={() => void run(async () => {
            const p = await invoke<Profile>('account_bind_email', { email, ...emailProof, oldEmailChallengeId: oldEmailProof?.emailChallengeId ?? null, oldEmailCode: oldEmailProof?.emailCode ?? null });
            applyProfile(p); setEmailEpoch(v => v + 1); notifyAccountChanged(); addToast({ type: 'success', message: t('mobile.account.profileSaved') });
          })}>{t('emailAuth.bind')}</button>
        </Section>
      )}

      {page === 'password' && (
        <Section title={t('mobile.account.changePassword')}>
          {!profile?.emailVerified && <p className="text-xs">{t('emailAuth.verifyFirst')}</p>}
          <p className="text-xs">{t('emailAuth.passwordRules')}</p>
          {field(t('mobile.account.oldPassword'), oldPw, setOldPw, '', 'password')}
          {field(t('mobile.account.newPassword'), newPw, setNewPw, '', 'password')}
          {field(t('mobile.account.newPasswordRepeat'), newPw2, setNewPw2, '', 'password')}
          <EmailVerification key={`password:${emailEpoch}`} purpose="change-password" disabled={busy || !profile?.emailVerified} onProof={setPasswordProof} onError={handle} />
          <button onClick={changePassword} disabled={busy || !profile?.emailVerified || !oldPw || !validNewPassword(newPw) || newPw !== newPw2 || !passwordProof} className={btn}>
            {t('mobile.account.changePassword')}
          </button>
          <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            {t('mobile.account.changePasswordHint')}
          </p>
        </Section>
      )}

      {page === 'twofactor' && (
        <Section title={t('mobile.account.twoFactor')}>
          {!profile?.emailVerified && <p className="text-xs">{t('emailAuth.verifyFirst')}</p>}
          {(profile?.totpEnabled || setup) && <EmailVerification key={`totp:${profile?.totpEnabled}:${emailEpoch}`} purpose={profile?.totpEnabled ? 'disable-2fa' : 'enable-2fa'} disabled={busy || !profile?.emailVerified} onProof={setTotpProof} onError={handle} />}
          {profile?.totpEnabled ? (
            <>
              <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('mobile.account.twoFactorOn')}
              </p>
              {field(t('mobile.account.twoFactorCode'), totpCode, setTotpCode, '123456')}
              <button onClick={() => void disable2fa()} disabled={busy || totpCode.trim().length < 6 || !totpProof} className={btn}>
                {t('mobile.account.twoFactorDisable')}
              </button>
            </>
          ) : setup ? (
            <>
              <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
                {t('mobile.account.twoFactorSetupHint')}
              </p>
              <div className="flex items-center gap-2">
                <code className="text-xs break-all flex-1" style={{ color: 'var(--color-text-primary)' }}>{setup.secret}</code>
                <button onClick={() => void copy(setup.secret)} className={btn} aria-label={t('mobile.account.copy')}>
                  <Copy className="w-4 h-4" />
                </button>
              </div>
              <div className="flex items-center gap-2">
                <code className="text-xs break-all flex-1" style={{ color: 'var(--color-text-secondary)' }}>{setup.otpauthUrl}</code>
                <button onClick={() => void copy(setup.otpauthUrl)} className={btn} aria-label={t('mobile.account.copy')}>
                  <Copy className="w-4 h-4" />
                </button>
              </div>
              {field(t('mobile.account.twoFactorCode'), totpCode, setTotpCode, '123456')}
              <div className="flex gap-2">
                <button onClick={() => void enable2fa()} disabled={busy || totpCode.trim().length < 6 || !totpProof} className={btn}>
                  {t('mobile.account.twoFactorEnable')}
                </button>
                <button onClick={() => setSetup(null)} disabled={busy} className={btn}>
                  {t('mobile.account.cancel')}
                </button>
              </div>
            </>
          ) : (
            <button onClick={() => void startSetup()} disabled={busy} className={btn}>
              {t('mobile.account.twoFactorSetup')}
            </button>
          )}
        </Section>
      )}

      {page === 'sync' && (
        <Section title={t('mobile.account.modelSync')}>
          <p className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>
            {t('mobile.account.modelSyncHint')}
          </p>
          <p className="text-xs" style={{ color: 'var(--color-text-primary)' }}>{syncText}</p>
          <button onClick={() => void syncModels()} disabled={busy} className={btn}>
            {t('mobile.account.modelSyncNow')}
          </button>
        </Section>
      )}

      {page === 'devices' && (
        <Section title={t('mobile.account.devices')}>
          <ul className="space-y-2">
            {devices.map((d) => (
              <li
                key={d.id}
                className="flex items-center gap-2 rounded-lg border px-3 py-2 text-xs"
                style={{ borderColor: 'var(--color-border)', color: 'var(--color-text-secondary)' }}
              >
                <div className="min-w-0 flex-1">
                  <p className="truncate" style={{ color: 'var(--color-text-primary)' }}>
                    {d.name || d.platform}
                    {d.current && (
                      <span className="ml-2" style={{ color: 'var(--color-accent)' }}>
                        {t('mobile.account.currentDevice')}
                      </span>
                    )}
                  </p>
                  <p className="truncate">
                    {d.platform} · {d.ip ?? '-'} · {t('mobile.account.lastSeen')}: {fmtTime(d.lastSeenAt ?? d.lastLoginAt)}
                  </p>
                </div>
                {!d.current && (
                  <button
                    onClick={() => void removeDevice(d.id)}
                    disabled={busy}
                    className="p-2 rounded-lg disabled:opacity-60"
                    aria-label={t('mobile.account.removeDevice')}
                    title={t('mobile.account.removeDevice')}
                    style={{ color: 'var(--color-danger)' }}
                  >
                    <Trash2 className="w-4 h-4" />
                  </button>
                )}
              </li>
            ))}
            {devices.length === 0 && (
              <li className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>-</li>
            )}
          </ul>
        </Section>
      )}

    </div>
  );
}
