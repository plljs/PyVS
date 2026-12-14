import { useI18n } from '../../i18n';
export interface PluginRecoveryReport {
  pending: boolean; busy: boolean; store: string; error: string | null;
  records: Array<{file: string; recordValid: boolean; error: string | null; target: string | null; kind?: 'single' | 'group'; canPreserveSettings?: boolean; journalSha256?: string | null; journalVersion?: number | null}>;
}
export function PluginRecoveryNotice({report, working, onRecover, onPreserveSettings, onRefresh, onCopy, onPreview}: {
  report: PluginRecoveryReport; working: boolean;
  onRecover: () => void; onPreserveSettings: () => void; onRefresh: () => void; onCopy: () => void;
  onPreview?: () => void;
}) {
  const {t} = useI18n();
  if (!report.pending) return null;
  const hasSettingConflict = report.records.some(record => record.error === 'settings_conflict');
  const hasGroupSettingConflict = report.records.some(record => record.error === 'settings_conflict' && record.kind === 'group');
  const hasIndexConflict = report.records.some(record => record.error === 'index_ownership_conflict');
  const hasLegacyJournal = report.records.some(record => record.error === 'legacy_index_ownership_unavailable');
  const blocked = !!report.error || report.records.length === 0 || report.records.some(record => !record.recordValid || (record.error !== null && record.error !== 'settings_conflict'));
  const canPreserve = hasSettingConflict && !blocked && report.records.every(record => record.error !== 'settings_conflict' || record.canPreserveSettings === true);
  return <section className="store-recovery" aria-labelledby="plugin-recovery-title" role="region">
    <h3 id="plugin-recovery-title">{t('plugins.recovery.title')}</h3>
    <p>{t(report.busy ? 'plugins.recovery.busy' : 'plugins.recovery.description')}</p>
    {(report.error || report.records.some(record => !record.recordValid)) && <p role="alert">{t('plugins.recovery.needsReview')}</p>}
    {hasSettingConflict && <p role="alert">{t(hasGroupSettingConflict ? 'plugins.recovery.groupSettingsConflict' : canPreserve ? 'plugins.recovery.settingsConflict' : 'plugins.recovery.needsReview')}</p>}
    {hasIndexConflict && <p role="alert">{t('plugins.recovery.indexConflict')}</p>}
    {hasLegacyJournal && <p role="alert">{t('plugins.recovery.legacyJournal')}</p>}
    {report.error === 'repair_in_progress' && <p role="alert">{t('plugins.recovery.repairInProgress')}</p>}
    <div className="store-recovery-actions">
      <button type="button" disabled={working || report.busy || blocked || hasSettingConflict} onClick={onRecover}>{t('plugins.recovery.retry')}</button>
      {canPreserve && <button type="button" disabled={working || report.busy} onClick={onPreserveSettings}>{t('plugins.recovery.preserveSettings')}</button>}
      {(hasLegacyJournal || report.error === 'repair_in_progress') && onPreview && <button type="button" disabled={working || report.busy} onClick={onPreview}>{t('plugins.recovery.preview')}</button>}
      <button type="button" disabled={working} onClick={onRefresh}>{t('plugins.recovery.refresh')}</button>
      <button type="button" onClick={onCopy}>{t('plugins.recovery.copy')}</button>
    </div>
    <details><summary>{t('plugins.recovery.diagnostics')}</summary><textarea readOnly aria-label={t('plugins.recovery.diagnostics')} value={JSON.stringify(report,null,2)} /></details>
  </section>;
}
