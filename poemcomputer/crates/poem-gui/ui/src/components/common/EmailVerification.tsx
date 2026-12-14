import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../../i18n';
import { normalizeInvokeError } from '../../utils/errors';
import { formatAccountError } from '../../utils/accountErrors';

export interface EmailProof { emailChallengeId: string; emailCode: string }

export function EmailVerification({ purpose, email, server, disabled, onProof, onError, label }: {
  purpose: string; email?: string; server?: string; disabled?: boolean;
  onProof: (proof: EmailProof | null) => void; onError?: (error: unknown) => void; label?: string;
}) {
  const { t } = useI18n();
  const [id, setId] = useState('');
  const [code, setCode] = useState('');
  const [until, setUntil] = useState(0);
  const [expiresAt, setExpiresAt] = useState(0);
  const [now, setNow] = useState(Date.now());
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState('');
  const version = useRef(0);
  const active = useRef(true);
  const gate = useRef(false);
  const proofCallback = useRef(onProof);
  proofCallback.current = onProof;
  useEffect(() => {
    active.current = true;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => { active.current = false; version.current++; window.clearInterval(timer); };
  }, []);
  useEffect(() => { version.current++; setId(''); setCode(''); setExpiresAt(0); setUntil(0); setSendError(''); proofCallback.current(null); }, [purpose, email, server]);
  useEffect(() => { proofCallback.current(id && code.length === 6 && now < expiresAt ? { emailChallengeId: id, emailCode: code } : null); }, [id, code, now, expiresAt]);
  const send = async () => {
    if (disabled || gate.current || Date.now() < until) return;
    gate.current = true; setSending(true); setSendError('');
    const request = version.current;
    try {
      const reply = await invoke<{ challengeId: string; retryAfter: number; expiresIn: number }>('account_send_email_code', { server: server ?? null, purpose, email: email ?? null });
      if (active.current && request === version.current) {
        if (!reply || !/^[a-f0-9]{48}$/.test(reply.challengeId) || !Number.isFinite(reply.expiresIn) || reply.expiresIn <= 0) throw new Error(t('emailAuth.sendFailed'));
        setId(reply.challengeId); setCode(''); proofCallback.current(null); setNow(Date.now());
        setExpiresAt(Date.now() + Math.min(3600, reply.expiresIn) * 1000);
        setUntil(Date.now() + (Number.isFinite(reply.retryAfter) ? Math.min(86400, Math.max(0, reply.retryAfter)) : 60) * 1000);
      }
    } catch (error) {
      if (active.current && request === version.current) {
        const retry = normalizeInvokeError(error).params?.retryAfter;
        if (typeof retry === 'number' && Number.isFinite(retry) && retry > 0) {
          setNow(Date.now()); setUntil(Date.now() + Math.min(86400, retry) * 1000);
        }
        setSendError(formatAccountError(error));
        onError?.(error);
      }
    }
    finally { gate.current = false; if (active.current) setSending(false); }
  };
  const remaining = Math.max(0, Math.ceil((until - now) / 1000));
  return <div className="space-y-2">
    <label className="block text-xs" style={{ color: 'var(--color-text-secondary)' }}>{label ?? t('emailAuth.code')}
      <div className="mt-1 flex gap-2"><input value={code} onChange={e => setCode(e.target.value.replace(/\D/g, '').slice(0, 6))} inputMode="numeric" autoComplete="one-time-code" disabled={disabled || sending || !id || now >= expiresAt} className="min-w-0 flex-1 rounded-lg border px-3 py-2 text-sm outline-none" style={{ backgroundColor: 'transparent', borderColor: 'var(--color-border)', color: 'var(--color-text-primary)' }} />
      <button type="button" className="glass-button shrink-0 rounded-lg px-3 py-2 text-xs disabled:opacity-50" disabled={disabled || sending || remaining > 0} onClick={() => void send()}>{sending ? t('emailAuth.sending') : remaining ? t('emailAuth.resend', { seconds: remaining }) : t('emailAuth.send')}</button></div>
    </label>
    {sendError && <p role="alert" className="text-xs" style={{ color: 'var(--color-danger, #ef4444)' }}>{sendError}</p>}
    <p role="status" aria-live="polite" className="text-xs" style={{ color: 'var(--color-text-secondary)' }}>{sending ? t('emailAuth.sending') : id ? t(now >= expiresAt ? 'emailAuth.expired' : 'emailAuth.sent') : t('emailAuth.hint')}</p>
  </div>;
}
