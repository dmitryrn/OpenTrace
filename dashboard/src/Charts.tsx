import { useEffect, useRef } from 'react';
import Chart from 'chart.js/auto';
import type { Call, DailyStat, StatsResponse } from './types';

const palette = ['#4fc3f7', '#81c784', '#ffd54f', '#ce93d8', '#ff8a65', '#4db6ac', '#a1887f', '#90a4ae', '#f48fb1', '#aed581'];
function Doughnut({ labels, values, theme }: { labels: string[]; values: number[]; theme: string }) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    if (!ref.current) return;
    const chart = new Chart(ref.current, { type: 'doughnut', data: { labels, datasets: [{ data: values, backgroundColor: palette, borderWidth: 0 }] }, options: { animation: false, plugins: { legend: { position: 'bottom', labels: { color: theme === 'light' ? '#555' : '#aaa', boxWidth: 10 } } } } });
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
    const chart = new Chart(ref.current, { type: 'bar', data: { labels: ['<100ms', '100–250', '250–500', '500ms–1s', '1–2s', '2–5s', '5s+'], datasets: [{ data: buckets, backgroundColor: ['#66bb6a', '#81c784', '#ffd54f', '#ffb74d', '#ff8a65', '#ef5350', '#c62828'] }] }, options: { indexAxis: 'y', animation: false, plugins: { legend: { display: false } }, scales: { x: { display: false }, y: { grid: { display: false }, ticks: { color: theme === 'light' ? '#555' : '#aaa' } } } } });
    return () => chart.destroy();
  }, [calls, theme]);
  return <canvas ref={ref} />;
}
export function Charts({ data, calls, theme }: { data: StatsResponse; calls: Call[]; theme: string }) {
  return <div className="charts-row">
    <div className="chart-card"><div className="section-label">Cost by provider</div><Doughnut labels={data.providers.map(p => p.provider)} values={data.providers.map(p => p.total_cost_usd)} theme={theme} /></div>
    <div className="chart-card"><div className="section-label">Cost by model</div><Doughnut labels={data.models.slice(0, 10).map(m => m.model)} values={data.models.slice(0, 10).map(m => m.total_cost_usd)} theme={theme} /></div>
    <div className="chart-card"><div className="section-label">Latency distribution</div><Latency calls={calls} theme={theme} /></div>
  </div>;
}
export function Heatmap({ days }: { days: DailyStat[] }) {
  const map = new Map(days.map(day => [day.date, day]));
  const max = Math.max(0, ...days.map(day => day.cost_usd));
  const cells = Array.from({ length: 90 }, (_, i) => {
    const date = new Date(); date.setDate(date.getDate() - 89 + i);
    const key = date.toISOString().slice(0, 10);
    return { key, stat: map.get(key) };
  });
  const monthLabels = cells.filter(({ key }, i) => i === 0 || key.slice(0, 7) !== cells[i - 1].key.slice(0, 7)).map(({ key }) => ({ key, x: Math.floor(cells.findIndex(c => c.key === key) / 7) * 12 }));
  return <div className="heatmap"><div className="section-label">Daily cost — 90 days</div><svg width={Math.ceil(90 / 7) * 12} height="104" aria-label="Daily cost heatmap">
    {cells.map(({ key, stat }, i) => <rect key={key} x={Math.floor(i / 7) * 12} y={i % 7 * 12 + 16} width="10" height="10" rx="2" fill={!stat?.cost_usd || !max ? '#303030' : `hsl(${stat.error_count ? 0 : 200},60%,${Math.round(15 + stat.cost_usd / max * 45)}%)`}><title>{key}: {stat?.calls ?? 0} calls, ${stat?.cost_usd ?? 0}</title></rect>)}
    {monthLabels.map(({ key, x }) => <text key={key} x={x} y="10" fill="var(--muted)" fontSize="9">{key.slice(5, 7)}/{key.slice(2, 4)}</text>)}
  </svg><div className="hint">Empty · low · mid · high</div></div>;
}
