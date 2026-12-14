/** Epoch/invalid values mean unknown history, never activity at app startup. */
export function sessionTimestamp(session: { updated_at?: string; created_at?: string }): string {
  for (const value of [session.updated_at, session.created_at]) {
    if (value && new Date(value).getTime() > 0) return value;
  }
  return '';
}
