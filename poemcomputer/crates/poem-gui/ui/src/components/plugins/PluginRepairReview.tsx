import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../../i18n';
import { formatInvokeError } from '../../utils/errors';
import { PluginRepairController, type PluginRepairResult } from '../../utils/pluginRepair';
import './PluginRepairReview.css';

export function PluginRepairReview({ isCurrent, onClose, onCompleted }: { isCurrent: () => boolean; onClose: () => void; onCompleted: (result: PluginRepairResult) => void }) {
  const { t } = useI18n();
  const current = useRef(isCurrent); current.current = isCurrent;
  const controller = useMemo(() => new PluginRepairController(() => current.current(), (command, args) => invoke(command, args)), []);
  const [state, setState] = useState(controller.snapshot());
  const panel = useRef<HTMLDivElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    controller.mount(); const unsubscribe = controller.subscribe(setState); void controller.refresh(); cancel.current?.focus();
    const refresh = () => { void controller.refresh(); };
    window.addEventListener('poem-plugin-catalog-changed', refresh);
    return () => { window.removeEventListener('poem-plugin-catalog-changed', refresh); unsubscribe(); controller.dispose(); previous?.focus(); };
  }, [controller]);
  const plan = state.plan;
  const changeLabels: Record<string, string> = {
    installed_index: 'plugins.repair.changeIndex', dependencies: 'plugins.repair.changeDependencies',
    plugin_settings: 'plugins.repair.changeSettings', plugin_files: 'plugins.repair.changeFiles',
  };
  const empty = plan && !plan.canApply && !plan.repairId && !plan.reason && plan.preview?.records?.length === 0 && !plan.preview?.reasons?.length;
  return createPortal(<div className="plugin-repair-overlay" onClick={event => event.stopPropagation()} onPointerDown={event => event.stopPropagation()} onKeyDown={event => {
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); if (!state.applying) onClose(); }
    if (event.key === 'Tab') {
      event.stopPropagation();
      const controls = Array.from(panel.current?.querySelectorAll<HTMLElement>('button:not(:disabled),input:not(:disabled),summary') || []);
      const first = controls[0], last = controls[controls.length - 1];
      if (!controls.includes(document.activeElement as HTMLElement)) { event.preventDefault(); first?.focus(); }
      else if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
      else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
    }
  }}>
    <div ref={panel} role="alertdialog" aria-modal="true" aria-busy={state.loading || state.applying} aria-labelledby="plugin-repair-review-title" aria-describedby="plugin-repair-review-description" className="plugin-repair-review">
      <h2 id="plugin-repair-review-title">{t(plan?.repairId ? 'plugins.repair.resumeTitle' : 'plugins.repair.title')}</h2>
      <p id="plugin-repair-review-description">{t('plugins.repair.description')}</p>
      {state.loading && <p role="status">{t('plugins.repair.loading')}</p>}
      {state.applying && <p role="status">{t('plugins.repair.applying')}</p>}
      {!!state.error && <p role="alert">{t(state.outcomeUnknown ? 'plugins.repair.unknown' : 'plugins.repair.failed')}</p>}
      {plan && !plan.canApply && <p role={empty ? 'status' : 'alert'}>{t(empty ? 'plugins.repair.none' : plan.reason === 'plugin_write_denied' ? 'plugins.repair.denied' : plan.reapproval ? 'plugins.repair.changed' : 'plugins.repair.notReady')}</p>}
      {plan?.canApply && plan.reapproval && <p role="alert">{t(plan.reapproval.resumingApproved ? 'plugins.repair.approvedResume' : 'plugins.repair.changed')}</p>}
      {!!plan?.reapproval?.changedAreas?.length && <ul>{plan.reapproval.changedAreas.map(area => <li key={area}>{t(changeLabels[area] ?? 'plugins.repair.changeOther')}</li>)}</ul>}
      {plan && <p>{t('plugins.repair.journals')}: {(plan.preview ?? plan.reapproval?.preview)?.records?.length ?? 0}</p>}
      {plan?.canApply && <label className="plugin-repair-confirm"><input type="checkbox" disabled={state.loading || state.applying} checked={state.confirmed} onChange={event => controller.confirm(state.revision, event.target.checked)} />{t(plan.reapproval ? 'plugins.repair.confirmRenewed' : 'plugins.repair.confirm')}</label>}
      {!!(plan || state.error) && <details><summary>{t('plugins.recovery.diagnostics')}</summary><pre>{plan ? JSON.stringify(plan, null, 2) : formatInvokeError(state.error)}</pre></details>}
      <div className="plugin-repair-actions">
        <button ref={cancel} type="button" disabled={state.applying} onClick={onClose}>{t('plugins.repair.close')}</button>
        <button type="button" disabled={state.applying || state.loading} onClick={() => void controller.refresh()}>{t('plugins.recovery.refresh')}</button>
        <button type="button" disabled={!state.confirmed || !plan?.canApply || state.loading || state.applying} onClick={() => {
          const revision = state.revision;
          void controller.apply(revision).then(result => { if (result && controller.isCurrent(revision)) onCompleted(result); });
        }}>{t(plan?.reapproval ? 'plugins.repair.reapprove' : plan?.repairId ? 'plugins.repair.resume' : 'plugins.repair.apply')}</button>
      </div>
    </div>
  </div>, document.body);
}
