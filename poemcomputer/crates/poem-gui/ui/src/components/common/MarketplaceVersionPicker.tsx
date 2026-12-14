import { useState } from 'react';
import { useI18n } from '../../i18n';

interface Release { id: string; version: string; prerelease: boolean }

export function MarketplaceVersionPicker<Item extends { name: string; installed: boolean; installed_version?: string }, Version extends Release>({ item, versions, onDownload, disabled }: {
  item: Item; versions: Version[]; onDownload: (item: Item, version: Version, allowDowngrade: boolean) => void; disabled: boolean;
}) {
  const { t } = useI18n();
  const [version, setVersion] = useState('');
  const [confirmed, setConfirmed] = useState(false);
  const choices = [...new Map(versions.map(release => [release.version, release])).values()];
  const selected = choices.find(release => release.version === version);
  let downgrade = false;
  if (selected && item.installed && item.installed_version) {
    const [targetCore, targetPre] = version.split('+')[0].split(/-(.*)/s);
    const [currentCore, currentPre] = item.installed_version.split('+')[0].split(/-(.*)/s);
    const target = targetCore.split('.').map(BigInt);
    const current = currentCore.split('.').map(BigInt);
    let order = 0;
    for (let i = 0; i < 3 && order === 0; i++) {
      const a = target[i] ?? 0n, b = current[i] ?? 0n;
      order = a < b ? -1 : a > b ? 1 : 0;
    }
    if (order === 0 && targetPre !== currentPre) {
      if (targetPre === undefined) order = 1;
      else if (currentPre === undefined) order = -1;
      else {
        const a = targetPre.split('.'), b = currentPre.split('.');
        for (let i = 0; i < Math.max(a.length, b.length) && order === 0; i++) {
          if (a[i] === b[i]) continue;
          if (a[i] === undefined) order = -1;
          else if (b[i] === undefined) order = 1;
          else if (/^\d+$/.test(a[i]) && /^\d+$/.test(b[i])) order = BigInt(a[i]) < BigInt(b[i]) ? -1 : 1;
          else if (/^\d+$/.test(a[i])) order = -1;
          else if (/^\d+$/.test(b[i])) order = 1;
          else order = a[i] < b[i] ? -1 : 1;
        }
      }
    }
    downgrade = order < 0;
  }
  return <section className="space-y-3 rounded-lg border p-3 themed-border">
    <h3 className="text-sm font-semibold">{t('plugins.version.title')}</h3>
    {item.installed_version && <p className="text-xs themed-text-secondary">{t('plugins.version.installed', { version: item.installed_version })}</p>}
    <select className="themed-input w-full" aria-label={t('plugins.version.select')} disabled={disabled} value={version} onChange={event => { setVersion(event.target.value); setConfirmed(false); }}>
      <option value="">{t('plugins.version.select')}</option>
      {choices.map(release => <option key={release.version} value={release.version}>{release.version}{release.prerelease ? ` (${t('plugins.marketplace.prerelease')})` : ''}</option>)}
    </select>
    <p className="text-xs themed-text-secondary">{t('plugins.version.policy')}</p>
    {downgrade && selected && <label className="flex gap-2 text-xs"><input type="checkbox" disabled={disabled} checked={confirmed} onChange={event => setConfirmed(event.target.checked)} />{t('plugins.version.confirm', { name: item.name, version })}</label>}
    <button type="button" className="theme-button w-full" disabled={disabled || !selected || item.installed && version === item.installed_version || downgrade && !confirmed} onClick={() => { if (selected) onDownload(item, selected, downgrade && confirmed); }}>{t('plugins.version.apply')}</button>
  </section>;
}
