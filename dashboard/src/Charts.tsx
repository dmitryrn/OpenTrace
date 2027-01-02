import { useEffect, useRef, useState } from 'react';
import Chart from 'chart.js/auto';
import type { Call, DailyStat, StatsResponse, TimeSeries } from './types';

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
function Doughnut({ labels, values, theme }: { labels: string[]; values: number[]; theme: string }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    if (!ref.current) return;
    const chart = new Chart(ref.current, { type: 'doughnut', data: { labels, datasets: [{ data: values, backgroundColor: palette, borderWidth: 0 }] }, options: { maintainAspectRatio: false, animation: false, plugins: { legend: { position: 'bottom', labels: { color: theme === 'light' ? '#555' : '#aaa', boxWidth: 10 } } } } });
    return () => chart.destroy();
  }, [labels, values, theme]);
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
  return <div className="charts-row">
    <div className="chart-card"><div className="section-label">Cost by provider</div><div className="summary-canvas"><Doughnut labels={data.providers.map(p => p.provider)} values={data.providers.map(p => p.total_cost_usd)} theme={theme} /></div></div>
    <div className="chart-card"><div className="section-label">Cost by model</div><div className="summary-canvas"><Doughnut labels={data.models.slice(0, 10).map(m => m.model)} values={data.models.slice(0, 10).map(m => m.total_cost_usd)} theme={theme} /></div></div>
    <div className="chart-card"><div className="section-label">Latency distribution</div><div className="summary-canvas"><Latency calls={calls} theme={theme} /></div></div>
  </div>;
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
