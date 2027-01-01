import { useMemo, useState } from 'react';
import { indexQuota, points, summarizeQuota, windows } from './quota';
import type { QuotaReading } from './types';

const number = (n?: number) => n == null ? '—' : n.toLocaleString();
function SummaryRow({ name, item }: { name: string; item: { calls?: number; input?: number; cached?: number; output?: number; five?: number; week?: number } }) {
  return <tr><td>{name}</td><td>{number(item.calls)}</td><td>{points(item.five)}</td><td>{points(item.week)}</td><td>{number(item.input)}</td><td>{number(item.cached)}</td><td>{number(item.output)}</td><td>{item.input == null || item.output == null ? '—' : number(item.input + item.output)}</td></tr>;
}
export function Accounts({ readings }: { readings: QuotaReading[] }) {
  const [hours, setHours] = useState(24);
  const indexed = useMemo(() => indexQuota(readings), [readings]);
  const { accounts, unknown } = summarizeQuota(indexed, hours ? Date.now() - hours * 3600000 : 0);
  return <section className="accounts">
    <label>Codex usage · <select value={hours} onChange={e => setHours(Number(e.target.value))}><option value="24">Last 24 hours</option><option value="5">Last 5 hours</option><option value="168">Last 7 days</option><option value="0">All retained calls</option></select></label>
    <p className="hint">Changes are observed percentage points (pp), not exact per-request consumption. Same-model readings are attributed to that model; model switches are separate. Rounding, cached readings, and other activity can affect estimates. — means no comparable reading.</p>
    <p>{accounts.size} tracked accounts · {unknown} calls without account ID excluded</p>
    {[...accounts].map(([id, account]) => <article className="quota-card" key={id}><strong>Account {id}</strong>
      {windows.map(key => { const q = account.last[key]; const value = q?.[key]; return <div key={key} className="quota-line">{key === 'five' ? '5 hours' : '7 days'} {value ? <><progress max="100" value={value.used}/>{value.used}% used · {Number((100 - value.used).toFixed(2))}% remaining · observed {new Date(q.timestamp).toLocaleString()}{value.reset ? ` · ${value.reset * 1000 < Date.now() ? 'window ended' : 'resets'} ${new Date(value.reset * 1000).toLocaleString()}` : ''}</> : ' · no reading'}</div>; })}
      <div className="table-scroll"><table><thead><tr>{['Model', 'Calls', '5h change', '7d change', 'Input', 'Cached input', 'Output', 'Total tokens'].map(h => <th key={h}>{h}</th>)}</tr></thead><tbody>
        {[...account.models].sort((a, b) => (b[1].five || 0) - (a[1].five || 0)).map(([name, item]) => <SummaryRow key={name} name={name} item={item} />)}
        {Object.keys(account.mixed).length > 0 && <SummaryRow name="Model switches" item={account.mixed} />}
        <SummaryRow name="Account total" item={account.total} />
      </tbody></table></div>
    </article>)}
  </section>;
}
