import type { QuotaReading, QuotaWindow } from './types';

export type WindowKey = 'five' | 'week';
export const windows: WindowKey[] = ['five', 'week'];
export function quotaDelta(before?: QuotaWindow | null, now?: QuotaWindow | null): number | null {
  if (!before?.reset || !now?.reset || Math.abs(now.reset - before.reset) > 2 || now.used < before.used) return null;
  return now.used - before.used;
}
export function indexQuota(rows: QuotaReading[]): QuotaReading[] {
  const last = new Map<string, QuotaReading>();
  return [...rows].sort((a, b) => a.timestamp.localeCompare(b.timestamp) || a.seq - b.seq).map(q => {
    const prev = q.account ? last.get(q.account) : undefined;
    const entry = { ...q, delta: { five: quotaDelta(prev?.five, q.five), week: quotaDelta(prev?.week, q.week) }, previous: prev?.timestamp, sameModel: prev?.model === q.model };
    if (q.account) last.set(q.account, entry);
    return entry;
  });
}
export const points = (n?: number | null) => n == null ? '—' : `+${Number(n.toFixed(2))} pp`;
export const quotaLabel = (q: QuotaReading | undefined, key: WindowKey) => !q?.[key] ? '—' : `${q[key].used}%${q.delta?.[key] == null ? '' : ` (${points(q.delta[key])})`}`;

export interface Totals { calls?: number; input?: number; output?: number; cached?: number; five?: number; week?: number }
export interface AccountSummary { models: Map<string, Totals>; total: Totals; mixed: Totals; last: Partial<Record<WindowKey, QuotaReading>> }
export function summarizeQuota(rows: QuotaReading[], since: number): { accounts: Map<string, AccountSummary>; unknown: number } {
  const accounts = new Map<string, AccountSummary>();
  let unknown = 0;
  for (const q of rows) {
    if (Date.parse(q.timestamp) < since) continue;
    if (!q.account) { unknown++; continue; }
    if (!accounts.has(q.account)) accounts.set(q.account, { models: new Map(), total: {}, mixed: {}, last: {} });
    const account = accounts.get(q.account)!;
    if (!account.models.has(q.model)) account.models.set(q.model, {});
    const model = account.models.get(q.model)!;
    for (const item of [account.total, model]) {
      item.calls = (item.calls || 0) + 1;
      for (const key of ['input', 'output', 'cached'] as const) if (q[key] != null) item[key] = (item[key] || 0) + q[key];
    }
    for (const key of windows) {
      if (q[key] && (!account.last[key] || q.timestamp >= account.last[key].timestamp)) account.last[key] = q;
      if (q.delta?.[key] == null || !q.previous || Date.parse(q.previous) < since) continue;
      for (const item of [account.total, q.sameModel ? model : account.mixed]) item[key] = (item[key] || 0) + q.delta[key];
    }
  }
  return { accounts, unknown };
}
