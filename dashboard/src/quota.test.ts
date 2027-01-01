import { describe, expect, it } from 'vitest';
import { indexQuota, summarizeQuota } from './quota';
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
});
