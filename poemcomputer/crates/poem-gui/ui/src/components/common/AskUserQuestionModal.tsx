import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../../i18n';
import { createPortal } from 'react-dom';
import { useMemo, useState } from 'react';
import { formatInvokeError } from '../../utils/errors';

export interface AskUserQuestionRequest {
  requestId: string;
  sessionId?: string;
  metadataSource?: string;
  questions: Array<{
    question: string;
    header?: string;
    multiSelect?: boolean;
    options?: Array<{ label: string; description?: string }>;
  }>;
}

export function AskUserQuestionModal({ request, onClose }: { request: AskUserQuestionRequest; onClose: () => void }) {
  const { t } = useI18n();
  const [answers, setAnswers] = useState<Record<string, string[]>>({});
  const [custom, setCustom] = useState<Record<string, string>>({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const complete = useMemo(() => request.questions.every((question) => {
    const selected = answers[question.question] || [];
    return selected.length > 0 || Boolean(custom[question.question]?.trim());
  }), [answers, custom, request.questions]);

  const toggle = (question: AskUserQuestionRequest['questions'][number], label: string) => {
    setError(null);
    setAnswers((current) => {
      const selected = current[question.question] || [];
      return {
        ...current,
        [question.question]: question.multiSelect
          ? (selected.includes(label) ? selected.filter((item) => item !== label) : [...selected, label])
          : [label],
      };
    });
  };

  const updateCustomAnswer = (question: string, value: string) => {
    setError(null);
    setCustom((current) => ({ ...current, [question]: value }));
  };

  const submit = async () => {
    if (submitting) return;
    if (!complete) {
      setError(t('askQuestion.incomplete'));
      return;
    }
    setError(null);
    setSubmitting(true);
    try {
      const result: Record<string, string> = {};
      for (const question of request.questions) {
        const text = custom[question.question]?.trim();
        const selected = answers[question.question] || [];
        result[question.question] = text || (question.multiSelect ? selected.join(', ') : selected[0]);
      }
      await invoke('submit_user_question', { request: { requestId: request.requestId, answers: result, annotations: null } });
      onClose();
    } catch (submitError) {
      setError(formatInvokeError(submitError));
    } finally {
      setSubmitting(false);
    }
  };

  const cancel = async () => {
    await invoke('cancel_user_question', { requestId: request.requestId }).catch(() => undefined);
    onClose();
  };

  return createPortal(
    <div className="fixed inset-0 flex items-center justify-center p-4 modal-overlay" style={{ zIndex: 9030 }}>
      <div className="modal-content modal-surface glass-dialog w-full max-w-2xl overflow-hidden">
        <div className="border-b p-4" style={{ borderColor: 'var(--glass-border)' }}>
          <h2 className="text-lg font-semibold" style={{ color: 'var(--color-text-primary)' }}>{t('askQuestion.title')}</h2>
          {request.metadataSource && <p className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{t('permission.source')}：{request.metadataSource}</p>}
        </div>
        <div className="max-h-[70vh] space-y-5 overflow-auto p-4">
          {request.questions.map((question) => (
            <section key={question.question} className="glass-inset rounded-lg p-3">
              {question.header && <div className="mb-1 text-xs font-medium" style={{ color: 'var(--color-accent)' }}>{question.header}</div>}
              <div className="mb-3 font-medium" style={{ color: 'var(--color-text-primary)' }}>{question.question}</div>
              <div className="space-y-2">
                {(question.options || []).map((option) => {
                  const selected = (answers[question.question] || []).includes(option.label);
                  return <button key={option.label} type="button" onClick={() => toggle(question, option.label)} className="block w-full rounded-lg border p-3 text-left" style={{ borderColor: selected ? 'var(--color-accent)' : 'var(--glass-border)', background: selected ? 'rgba(59,130,246,.12)' : 'transparent' }}>
                    <div style={{ color: 'var(--color-text-primary)' }}>{option.label}</div>
                    {option.description && <div className="mt-1 text-xs" style={{ color: 'var(--color-text-secondary)' }}>{option.description}</div>}
                  </button>;
                })}
                <textarea value={custom[question.question] || ''} onChange={(event) => updateCustomAnswer(question.question, event.target.value)} placeholder={t('askQuestion.customAnswer')} className="glass-input min-h-20 w-full rounded-lg p-2 text-sm" />
              </div>
            </section>
          ))}
        </div>
        {error && (
          <div className="mx-4 mb-2 rounded-lg border px-3 py-2 text-sm" role="alert" style={{ borderColor: 'color-mix(in srgb, var(--color-danger) 55%, transparent)', color: 'var(--color-danger)', background: 'color-mix(in srgb, var(--color-danger) 10%, transparent)' }}>
            {error}
          </div>
        )}
        <div className="flex justify-end gap-2 border-t p-4" style={{ borderColor: 'var(--glass-border)' }}>
          <button type="button" onClick={cancel} disabled={submitting} className="rounded px-4 py-2 disabled:opacity-50">{t('common.cancel')}</button>
          <button type="button" disabled={submitting} aria-disabled={!complete} aria-busy={submitting} onClick={() => void submit()} className="rounded px-4 py-2 text-white transition-opacity disabled:cursor-not-allowed disabled:opacity-50" style={{ background: 'var(--color-accent)' }}>{submitting ? t('askQuestion.submitting') : t('askQuestion.submit')}</button>
        </div>
      </div>
    </div>, document.body,
  );
}
