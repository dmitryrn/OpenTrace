import { useEffect, useRef, useState, type MouseEvent } from 'react';
import Chart from 'chart.js/auto';
import { currentQuota, summarizeQuota, type WindowKey } from './quota';
import type { Call, DailyStat, QuotaReading, StatsResponse, TimeSeries } from './types';

const palette = ['#4fc3f7', '#81c784', '#ffd54f', '#ce93d8', '#ff8a65', '#4db6ac', '#a1887f', '#90a4ae', '#f48fb1', '#aed581'];

function Trend({ series, theme, tokens }: { series: TimeSeries; theme: string; tokens: boolean }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    if (!ref.current) return;
    const { bucket_seconds: width, buckets } = series;
    const byTime = new Map(buckets.map(b => [b.start, b]));
    const { start, end } = series;
    const times: number[] = [];
    if (start != null && end != null) for (let t = start; t <= end && times.length < 1000; t += width) times.push(t);
    const labels = times.map(t => new Date(t * 1000).toLocaleString());
    const values = (key: 'calls' | 'input_tokens' | 'output_tokens') => times.map(t => byTime.has(t) ? byTime.get(t)![key] : 0);
    const datasets = tokens ? [
      { label: 'Input', data: values('input_tokens'), borderColor: '#4fc3f7', backgroundColor: '#4fc3f7', yAxisID: 'y' },
      { label: 'Output', data: values('output_tokens'), borderColor: '#ffb74d', backgroundColor: '#ffb74d', yAxisID: 'output' },
    ] : [{ label: 'Requests', data: values('calls'), borderColor: '#4fc3f7', backgroundColor: '#4fc3f7', yAxisID: 'y' }];
    const color = theme === 'light' ? '#555' : '#aaa';
    const chart = new Chart(ref.current, { type: 'line', data: { labels, datasets }, options: { responsive: true, maintainAspectRatio: false, animation: false, elements: { point: { radius: 1 }, line: { tension: 0 } }, plugins: { legend: { display: false } }, scales: { x: { ticks: { color, maxTicksLimit: 7, maxRotation: 0, callback(value, index, ticks) { const date = new Date(times[Number(value)] * 1000); if (width >= 86400) return date.toLocaleDateString(undefined, { month: 'short', day: 'numeric', ...(width >= 31536000 ? { year: 'numeric' } : {}) }); const previous = index > 0 ? new Date(times[Number(ticks[index - 1].value)] * 1000) : null; const changed = !previous || previous.toDateString() !== date.toDateString(); const time = date.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' }); return changed ? [date.toLocaleDateString(undefined, { month: 'short', day: 'numeric' }), time] : time; } }, grid: { display: false } }, y: { beginAtZero: true, ticks: { color }, title: { display: tokens, text: 'Input tokens', color } }, ...(tokens ? { output: { position: 'right' as const, beginAtZero: true, grid: { drawOnChartArea: false }, ticks: { color }, title: { display: true, text: 'Output tokens', color } } } : {}) } } });
    return () => chart.destroy();
  }, [series, theme, tokens]);
  return <canvas ref={ref} aria-label={tokens ? 'Input and output tokens over time' : 'Requests over time'} role="img" />;
}

export function TimeSeriesCharts({ series, theme, stats }: { series: TimeSeries; theme: string; stats: StatsResponse['stats'] }) {
  const width = series.bucket_seconds;
  const interval = width < 3600 ? `${width / 60} min` : width < 86400 ? `${width / 3600} hour${width > 3600 ? 's' : ''}` : `${width / 86400} days`;
  const format = (n: number | null) => n == null ? '—' : Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 }).format(n);
  const cachedPercent = stats.cached_input_tokens != null && stats.cache_reported_input_tokens > 0 ? ` (${(100 * stats.cached_input_tokens / stats.cache_reported_input_tokens).toFixed(1)}%)` : '';
  return <div className="trend-row"><div className="chart-card"><div className="section-label">Requests over time · {interval} buckets</div><div className="trend-header"><div className="token-totals"><span>Calls <strong>{stats.total_calls.toLocaleString()}</strong></span></div></div><div className="trend-canvas"><Trend series={series} theme={theme} tokens={false} /></div></div><div className="chart-card"><div className="section-label">Tokens over time · {interval} buckets</div><div className="trend-header"><div className="token-totals"><span title={`${stats.total_input_tokens.toLocaleString()} input tokens`}>Input <strong>{format(stats.total_input_tokens)}</strong></span><span title={stats.cached_input_tokens == null ? 'No cache usage reported' : `${stats.cached_input_tokens.toLocaleString()} cached tokens; percentage based on ${stats.cache_reported_input_tokens.toLocaleString()} input tokens on calls reporting cache usage`}>Cached <strong>{format(stats.cached_input_tokens)}{cachedPercent}</strong></span><span title={`${stats.total_output_tokens.toLocaleString()} output tokens`}>Output <strong>{format(stats.total_output_tokens)}</strong></span></div><div className="trend-legend"><span><i className="legend-input" />Input</span><span><i className="legend-output" />Output</span></div></div><div className="trend-canvas"><Trend series={series} theme={theme} tokens /></div><div className="hint">Input includes cached tokens. Cache percentage is based on calls reporting cache usage.</div></div></div>;
}
function Doughnut({ labels, values, theme, quota = false }: { labels: string[]; values: number[]; theme: string; quota?: boolean }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    if (!ref.current) return;
    const chart = new Chart(ref.current, { type: 'doughnut', data: { labels, datasets: [{ data: values, backgroundColor: palette, borderWidth: 0 }] }, options: { maintainAspectRatio: false, animation: false, plugins: { legend: { position: 'bottom', labels: { color: theme === 'light' ? '#555' : '#aaa', boxWidth: 10 } }, ...(quota ? { tooltip: { callbacks: { label: (context) => `${context.label}: ${Number(context.parsed.toFixed(2))} pp` } } } : {}) } } });
    return () => chart.destroy();
  }, [labels, values, theme, quota]);
  return <canvas ref={ref} />;
}
function Latency({ calls, theme }: { calls: Call[]; theme: string }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    if (!ref.current) return;
    const bounds = [100, 250, 500, 1000, 2000, 5000];
    const buckets = Array(7).fill(0) as number[];
    for (const call of calls) { const index = bounds.findIndex(b => call.latency_ms < b); buckets[index < 0 ? 6 : index]++; }
    const chart = new Chart(ref.current, { type: 'bar', data: { labels: ['<100ms', '100–250', '250–500', '500ms–1s', '1–2s', '2–5s', '5s+'], datasets: [{ data: buckets, backgroundColor: ['#66bb6a', '#81c784', '#ffd54f', '#ffb74d', '#ff8a65', '#ef5350', '#c62828'] }] }, options: { indexAxis: 'y', maintainAspectRatio: false, animation: false, plugins: { legend: { display: false } }, scales: { x: { display: false }, y: { grid: { display: false }, ticks: { color: theme === 'light' ? '#555' : '#aaa' } } } } });
    return () => chart.destroy();
  }, [calls, theme]);
  return <canvas ref={ref} />;
}
export function Charts({ data, calls, theme }: { data: StatsResponse; calls: Call[]; theme: string }) {
  const total = (item: { total_input_tokens: number; total_output_tokens: number }) => item.total_input_tokens + item.total_output_tokens;
  const providers = data.providers.slice().sort((a, b) => total(b) - total(a));
  const models = data.models.slice().sort((a, b) => total(b) - total(a)).slice(0, 10);
  return <div className="charts-row">
    <div className="chart-card"><div className="section-label">Total tokens by provider</div><div className="summary-canvas"><Doughnut labels={providers.map(p => p.provider)} values={providers.map(total)} theme={theme} /></div></div>
    <div className="chart-card"><div className="section-label">Total tokens by model · top 10</div><div className="summary-canvas"><Doughnut labels={models.map(m => m.model)} values={models.map(total)} theme={theme} /></div></div>
    <div className="chart-card"><div className="section-label">Latency distribution</div><div className="summary-canvas"><Latency calls={calls} theme={theme} /></div></div>
  </div>;
}

export function QuotaChart({ readings, since, theme }: { readings: QuotaReading[]; since: number; theme: string }) {
  const [selected, setSelected] = useState('');
  const [windowKey, setWindowKey] = useState<WindowKey>('five');
  const currentWindowFromUrl = (): WindowKey => new URLSearchParams(window.location.search).get('currentQuotaWindow') === 'week' ? 'week' : 'five';
  const [currentWindow, setCurrentWindow] = useState<WindowKey>(currentWindowFromUrl);
  useEffect(() => { const restore = () => { setCurrentWindow(currentWindowFromUrl()); setBarTooltip(null); }; window.addEventListener('popstate', restore); return () => window.removeEventListener('popstate', restore); }, []);
  const [barTooltip, setBarTooltip] = useState<{ text: string; x: number; y: number } | null>(null);
  const lastSeen = new Map<string, string>();
  for (const reading of readings) if (reading.account && (!lastSeen.has(reading.account) || reading.timestamp > lastSeen.get(reading.account)!)) lastSeen.set(reading.account, reading.timestamp);
  const accounts = [...lastSeen].sort((a, b) => b[1].localeCompare(a[1]));
  const accountId = lastSeen.has(selected) ? selected : accounts[0]?.[0];
  const summary = summarizeQuota(readings, since).accounts.get(accountId ?? '');
  const values = [...(summary?.models ?? [])].flatMap(([name, item]) => item[windowKey] != null && item[windowKey]! > 0 ? [{ name, value: item[windowKey]! }] : []);
  values.sort((a, b) => b.value - a.value);
  const mixed = summary?.mixed[windowKey];
  if (mixed != null && mixed > 0) values.push({ name: 'Model switches', value: mixed });
  const current = currentQuota(readings, currentWindow, Date.now());
  const models = [...new Set(current.flatMap(a => [...a.models.keys()]))].sort();
  const formatPoints = (value: number) => Number(value.toFixed(2)).toLocaleString();
  const barHover = (text: string) => ({ onMouseEnter: (event: MouseEvent<HTMLSpanElement>) => setBarTooltip({ text, x: event.clientX, y: event.clientY }), onMouseMove: (event: MouseEvent<HTMLSpanElement>) => setBarTooltip({ text, x: event.clientX, y: event.clientY }), onMouseLeave: () => setBarTooltip(null) });
  return <div className="quota-chart-row"><div className="chart-card quota-chart"><div className="section-label">Codex quota change by model within time range</div>
    <div className="quota-chart-controls"><label>Account <select value={accountId ?? ''} onChange={e => setSelected(e.target.value)} disabled={!accounts.length}>{accounts.length ? accounts.map(([id, seen]) => <option key={id} value={id}>{id.slice(0, 8)} · last seen {new Date(seen).toLocaleDateString()}</option>) : <option value="">No accounts recorded</option>}</select></label>
      <label>Quota window <select value={windowKey} onChange={e => setWindowKey(e.target.value as WindowKey)}><option value="five">5 hours</option><option value="week">7 days</option></select></label></div>
    {values.length ? <div className="summary-canvas"><Doughnut labels={values.map(v => v.name)} values={values.map(v => v.value)} theme={theme} quota /></div> : <p className="hint">No positive comparable quota changes for this account and time range.</p>}
  </div><div className="chart-card quota-chart"><div className="section-label">Current Codex quota by account</div>
    <div className="quota-chart-controls"><label>Quota window <select value={currentWindow} onChange={e => { const value = e.target.value as WindowKey; const url = new URL(window.location.href); url.searchParams.set('currentQuotaWindow', value); window.history.pushState(null, '', url); setBarTooltip(null); setCurrentWindow(value); }}><option value="five">5 hours</option><option value="week">7 days</option></select></label></div>
    {accounts.length === 0 && <p className="hint">No accounts recorded.</p>}
    {accounts.map(([id, seen]) => { const account = current.find(a => a.account === id); return <div className="quota-bar-row" key={id}><div className="quota-bar-label"><span title={id}>{id.slice(0, 8)}</span><span>{account?.active ? `${formatPoints(account.used)}% used` : account ? 'Last window ended or reset unknown' : 'No quota reading'}</span></div>
      {account?.active && <div className="quota-stacked-bar" role="img" aria-label={`${id.slice(0, 8)}: ${formatPoints(account.used)}% used, ${formatPoints(account.remaining)}% remaining`}>
        {[...account.models].map(([model, value]) => <span key={model} style={{ width: `${value}%`, background: palette[models.indexOf(model) % palette.length] }} {...barHover(`${model}: ${formatPoints(value)} pp`)} />)}
        {account.mixed > 0 && <span style={{ width: `${account.mixed}%`, background: '#bd87d7' }} {...barHover(`Model switches: ${formatPoints(account.mixed)} pp`)} />}
        {account.unattributed > 0 && <span style={{ width: `${account.unattributed}%`, background: '#77838c' }} {...barHover(`Unattributed: ${formatPoints(account.unattributed)} pp`)} />}
        <span style={{ width: `${account.remaining}%` }} className="quota-remaining" {...barHover(`Remaining: ${formatPoints(account.remaining)}%`)} />
      </div>}<div className="hint">Last {account ? 'quota reading' : 'seen'}: {new Date(account?.last.timestamp ?? seen).toLocaleString()}</div></div>; })}
    {models.length > 0 && <div className="quota-bar-legend">{models.map((model, i) => <span key={model}><i style={{ background: palette[i % palette.length] }} />{model}</span>)}</div>}
    <div className="quota-bar-legend"><span><i style={{ background: '#bd87d7' }} />Model switches</span><span><i style={{ background: '#77838c' }} />Unattributed</span><span><i className="quota-remaining" />Remaining</span></div>
    {barTooltip && <div className="heatmap-tooltip quota-bar-tooltip" role="tooltip" style={{ left: Math.max(Math.min(158, window.innerWidth / 2), Math.min(barTooltip.x, window.innerWidth - Math.min(158, window.innerWidth / 2))), top: Math.max(55, barTooltip.y) }}><strong>{barTooltip.text}</strong></div>}
  </div></div>;
}
export function Heatmap({ days }: { days: DailyStat[] }) {
  const [hovered, setHovered] = useState<{ key: string; stat?: DailyStat; x: number; y: number } | null>(null);
  const map = new Map(days.map(day => [day.date, day]));
  const volume = (day: DailyStat) => (day.input_tokens ?? 0) + (day.output_tokens ?? 0);
  const max = Math.max(0, ...days.map(volume));
  const cells = Array.from({ length: 90 }, (_, i) => {
    const date = new Date(); date.setDate(date.getDate() - 89 + i);
    const key = date.toISOString().slice(0, 10);
    return { key, stat: map.get(key) };
  });
  const monthLabels = cells.filter(({ key }, i) => i === 0 || key.slice(0, 7) !== cells[i - 1].key.slice(0, 7)).map(({ key }) => ({ key, x: Math.floor(cells.findIndex(c => c.key === key) / 7) * 12 }));
  return <div className="heatmap"><div className="section-label">Daily tokens — 90 days (UTC)</div><svg width={Math.ceil(90 / 7) * 12} height="104" aria-label="Daily token volume heatmap">
    {cells.map(({ key, stat }, i) => <rect key={key} x={Math.floor(i / 7) * 12} y={i % 7 * 12 + 16} width="10" height="10" rx="2" fill={!stat || !volume(stat) || !max ? '#303030' : `hsl(200,60%,${Math.round(15 + volume(stat) / max * 45)}%)`} onMouseEnter={event => { const rect = event.currentTarget.getBoundingClientRect(); setHovered({ key, stat, x: rect.left + rect.width / 2, y: rect.top }); }} onMouseLeave={() => setHovered(null)} />)}
    {monthLabels.map(({ key, x }) => <text key={key} x={x} y="10" fill="var(--muted)" fontSize="9">{key.slice(5, 7)}/{key.slice(2, 4)}</text>)}
  </svg><div className="heatmap-legend" aria-label="Token volume: no recorded tokens, then lower to higher relative to the busiest day"><span>No tokens</span><i style={{ background: '#303030' }} /><span>Less</span>{[15, 25, 35, 45, 60].map(lightness => <i key={lightness} style={{ background: `hsl(200,60%,${lightness}%)` }} />)}<span>More</span></div>{hovered && <div className="heatmap-tooltip" role="tooltip" style={{ left: Math.min(Math.max(hovered.x, 125), window.innerWidth - 125), top: hovered.y }}><strong>{hovered.key} UTC</strong>{hovered.stat ? <><div>Total <b>{volume(hovered.stat).toLocaleString()}</b> tokens</div><div>Input {hovered.stat.input_tokens?.toLocaleString() ?? 'unknown'}</div><div>Cached {hovered.stat.cached_tokens?.toLocaleString() ?? 'unknown'}</div><div>Output {hovered.stat.output_tokens?.toLocaleString() ?? 'unknown'}</div><div>{hovered.stat.calls.toLocaleString()} calls</div></> : <div>No calls</div>}</div>}</div>;
}
