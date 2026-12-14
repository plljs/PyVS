import { useI18n } from '../../i18n';
import './activity.css';

export function ThinkingIndicator() {
  const { t } = useI18n();
  return <div className="reply-thinking-indicator" role="status" aria-live="polite">
    <span className="activity-text-shimmer">{t('message.thinkingActive')}</span>
    <span className="reply-thinking-dots" aria-hidden="true"><span /><span /><span /></span>
  </div>;
}
