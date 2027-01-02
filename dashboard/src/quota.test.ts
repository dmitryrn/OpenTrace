import { describe, expect, it } from 'vitest';
import { currentQuota, indexQuota, summarizeQuota } from './quota';
import type { QuotaReading } from './types';

describe('account quota attribution', () => {
  it('excludes resets and model switches from per-model deltas', () => {
    const rows = [
      ['a', 'x', 20, 100], ['b', 'y', 80, 100], ['a', 'x', 23, 101], ['a', 'y', 25, 100],
      ['a', 'y', 27, 200], ['a', 'y', 27, 200], [null, 'x', 50, 100],
    ].map(([account, model, used, reset], i) => ({
      id: String(i), seq: i, account: account as string | null, model: model as string,
      five: { used: used as number, reset: reset as number }, week: null,
      timestamp: new Date(1000 * i).toISOString(), input: 10, output: 1, cached: 0,
    })) satisfies QuotaReading[];
    const indexed = indexQuota(rows);
    const { accounts, unknown } = summarizeQuota(indexed, 0);
    expect(unknown).toBe(1);
    expect(accounts.get('b')?.total.five).toBeUndefined();
    const a = accounts.get('a')!;
    expect(a.total.calls).toBe(5);
    expect(a.total.input).toBe(50);
    expect(a.models.get('x')?.five).toBe(3);
    expect(a.models.get('y')?.five).toBe(0);
    expect(a.mixed.five).toBe(2);
    expect(a.total.five).toBe(5);
    expect(summarizeQuota(indexed, 2000).accounts.get('a')?.total.five).toBe(2);
  });

  it('requires both readings within the range and tracks quota windows independently', () => {
    const rows: QuotaReading[] = [
      { id: '1', seq: 1, account: 'a', model: 'x', timestamp: new Date(1000).toISOString(), input: null, output: null, cached: null, five: { used: 10, reset: 100 }, week: { used: 20, reset: 300 } },
      { id: '2', seq: 2, account: 'a', model: 'x', timestamp: new Date(2000).toISOString(), input: null, output: null, cached: null, five: { used: 12, reset: 100 }, week: { used: 23, reset: 300 } },
      { id: '3', seq: 3, account: 'a', model: 'y', timestamp: new Date(3000).toISOString(), input: null, output: null, cached: null, five: { used: 13, reset: 100 }, week: { used: 24, reset: 400 } },
    ];
    const summary = summarizeQuota(indexQuota(rows), 2000).accounts.get('a')!;
    expect(summary.models.get('x')?.five).toBeUndefined();
    expect(summary.mixed.five).toBe(1);
    expect(summary.total.week).toBeUndefined();
  });

  it('splits current window into observed, switched, unattributed and remaining', () => {
    const rows: QuotaReading[] = [
      { id: '1', seq: 1, account: 'a', model: 'x', timestamp: new Date(1000).toISOString(), input: null, output: null, cached: null, five: { used: 10, reset: 10000 }, week: null },
      { id: '2', seq: 2, account: 'a', model: 'x', timestamp: new Date(2000).toISOString(), input: null, output: null, cached: null, five: { used: 12, reset: 10000 }, week: null },
      { id: '3', seq: 3, account: 'a', model: 'y', timestamp: new Date(3000).toISOString(), input: null, output: null, cached: null, five: { used: 15, reset: 10000 }, week: null },
    ];
    const [account] = currentQuota(indexQuota(rows), 'five', 4000);
    expect(account.models.get('x')).toBe(2);
    expect(account.mixed).toBe(3);
    expect(account.unattributed).toBe(10);
    expect(account.remaining).toBe(85);
    expect(currentQuota(indexQuota(rows), 'five', 10000000)[0].active).toBe(false);
  });
});
