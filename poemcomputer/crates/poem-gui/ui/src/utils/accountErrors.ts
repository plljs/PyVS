import { formatInvokeError, normalizeInvokeError } from './errors';

/** Older installed dictionaries may omit {detail} from the account template. */
export function formatAccountError(error: unknown): string {
  const message = formatInvokeError(error);
  const detail = normalizeInvokeError(error).detail?.trim();
  return detail && !message.includes(detail) ? `${message}: ${detail}` : message;
}
