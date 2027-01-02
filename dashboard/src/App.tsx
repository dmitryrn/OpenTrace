import { useCallback, useEffect, useMemo, useState } from 'react';
import { Accounts } from './Accounts';
import { Charts, Heatmap, QuotaChart, TimeSeriesCharts } from './Charts';
import { formatExport, type ExportFormat } from './export';
import { indexQuota, quotaLabel } from './quota';
import type { AgentStats, Call, DailyStat, QuotaReading, StatsResponse, TimeSeries } from './types';

type Tab = 'calls' | 'accounts' | 'agents' | 'workflows';
type Range = '1h' | '24h' | '1w' | '2w' | '3w' | '30d' | '3m' | '6m' | '1y' | 'all';
const ranges: [Range, string, number][] = [['1h', 'Last hour', 1], ['24h', 'Last 24 hours', 24], ['1w', 'Last week', 168], ['2w', 'Last 2 weeks', 336], ['3w', 'Last 3 weeks', 504], ['30d', 'Last 30 days', 720], ['3m', 'Last 3 months', 0], ['6m', 'Last 6 months', 0], ['1y', 'Last year', 0], ['all', 'All time', 0]];
const rangeFromUrl = (): Range => { const value = new URLSearchParams(window.location.search).get('range'); return ranges.some(([key]) => key === value) ? value as Range : '24h'; };
const rangeSince = (range: Range) => { if (range === 'all') return undefined; const date = new Date(); if (range === '3m' || range === '6m') { const day = date.getUTCDate(); date.setUTCDate(1); date.setUTCMonth(date.getUTCMonth() - (range === '3m' ? 3 : 6)); date.setUTCDate(Math.min(day, new Date(Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 0)).getUTCDate())); } else if (range === '1y') { const month = date.getUTCMonth(); date.setUTCFullYear(date.getUTCFullYear() - 1); if (date.getUTCMonth() !== month) date.setUTCDate(0); } else date.setTime(date.getTime() - ranges.find(([key]) => key === range)![2] * 3600_000); return date.toISOString(); };
const cost = (v: number | null | undefined) => v == null ? '—' : `$${v.toFixed(6)}`;
const shortCost = (v: number | null | undefined) => v == null ? '—' : `$${v.toFixed(2)}`;
const ms = (v: number | null | undefined) => v == null ? '—' : `${v}ms`;
const time = (s: string) => new Date(s).toLocaleString();
async function json<T>(url: string): Promise<T> { const response = await fetch(url); if (!response.ok) throw new Error(`${response.status}: ${await response.text()}`); return response.json() as Promise<T>; }

function Detail({ call, quota, close, onAgent, onWorkflow }: { call: Call; quota?: QuotaReading; close: () => void; onAgent: (name: string) => void; onWorkflow: (id: string) => void }) {
  const capture = call.capture;
  const groups: [string, [string, unknown][]][] = [
    ['Metadata', [['id', call.id], ['timestamp', call.timestamp], ['provider', call.provider], ['model', call.model], ['endpoint', call.endpoint], ['method', capture?.method], ['client', call.client], ['streaming', String(capture?.streaming ?? false)], ['include_usage added', String(capture?.usage_injected ?? false)], ['incomplete', capture?.incomplete], ['status', call.status_code], ['provider_request_id', call.provider_request_id], ['agent', call.agent_name], ['workflow', call.workflow_id], ['span', call.span_name]]],
    ['Timing', [['latency', ms(call.latency_ms)], ['ttft', ms(call.ttft_ms)]]],
    ['Cost', [['input tokens', call.input_tokens], ['output tokens', call.output_tokens], ['cost', cost(call.cost_usd)], ['source', call.cost_usd == null ? 'unavailable' : 'reported or estimated']]],
  ];
  if (quota) groups.unshift(['Subscription · change since previous reading', [['Account', quota.account || 'Unidentified'], ['5 hours', quotaLabel(quota, 'five')], ['7 days', quotaLabel(quota, 'week')]]]);
  const blobs: [string, unknown][] = [['Request headers (redacted)', capture?.request_headers], ['Response headers (redacted)', capture?.response_headers], ['Stream preview', capture?.preview], ['Response usage', capture?.usage], ['Request', call.request_body], [capture?.streaming ? 'Raw response stream (SSE)' : 'Response', call.response_body], ['Error', call.error]];
  return <aside className="detail" role="dialog" aria-label="Call detail"><div className="detail-header"><strong>Call Detail</strong><button onClick={close} aria-label="Close">✕</button></div>
    {groups.map(([title, rows]) => <section key={title}><h3>[ {title} ]</h3><table><tbody>{rows.filter(([, v]) => v != null).map(([k, v]) => <tr key={k}><td>{k}</td><td>{String(v)}</td></tr>)}</tbody></table></section>)}
    {call.agent_name && <button className="link" onClick={() => onAgent(call.agent_name!)}>Filter by agent →</button>}
    {call.workflow_id && <button className="link" onClick={() => onWorkflow(call.workflow_id!)}>View workflow →</button>}
    {blobs.filter(([, value]) => value).map(([title, value]) => <section key={title}><h3>[ {title} ]</h3><details><summary>Click to expand</summary><pre>{typeof value === 'string' ? value : JSON.stringify(value, null, 2)}</pre></details></section>)}
  </aside>;
}

export default function App() {
  const [theme, setTheme] = useState(localStorage.getItem('ot-theme') || 'dark');
  const [range, setRange] = useState<Range>(rangeFromUrl);
  const [tab, setTab] = useState<Tab>('calls');
  const [stats, setStats] = useState<StatsResponse | null>(null);
  const [series, setSeries] = useState<TimeSeries | null>(null);
  const [calls, setCalls] = useState<Call[]>([]);
  const [readings, setReadings] = useState<QuotaReading[]>([]);
  const [days, setDays] = useState<DailyStat[]>([]);
  const [agents, setAgents] = useState<AgentStats[]>([]);
  const [selected, setSelected] = useState<Call | null>(null);
  const [workflow, setWorkflow] = useState<{ id: string; calls: Call[]; total_cost_usd: number; total_latency_ms: number } | null>(null);
  const [model, setModel] = useState(localStorage.getItem('ot-filter-model') || '');
  const [provider, setProvider] = useState(localStorage.getItem('ot-filter-provider') || '');
  const [agent, setAgent] = useState(localStorage.getItem('ot-filter-agent') || '');
  const [errors, setErrors] = useState(false);
  const [search, setSearch] = useState('');
  const [limit, setLimit] = useState(100);
  const [sort, setSort] = useState<{ col: keyof Call | 'account'; asc: boolean } | null>(null);
  const [status, setStatus] = useState('Loading…');
  const [clock, setClock] = useState(Date.now());
  useEffect(() => { const timer = setInterval(() => setClock(Date.now()), 30000); return () => clearInterval(timer); }, []);
  useEffect(() => { document.documentElement.dataset.theme = theme; localStorage.setItem('ot-theme', theme); }, [theme]);
  useEffect(() => { const onPopState = () => setRange(rangeFromUrl()); window.addEventListener('popstate', onPopState); return () => window.removeEventListener('popstate', onPopState); }, []);
  function changeRange(value: Range) { const url = new URL(window.location.href); url.searchParams.set('range', value); window.history.pushState(null, '', url); setRange(value); }
  useEffect(() => { localStorage.setItem('ot-filter-model', model); localStorage.setItem('ot-filter-provider', provider); localStorage.setItem('ot-filter-agent', agent); }, [model, provider, agent]);

  const params = new URLSearchParams({ limit: String(limit) });
  if (model) params.set('model', model);
  if (provider) params.set('provider', provider);
  if (agent) params.set('agent', agent);
  if (errors) params.set('errors', 'true');
  const callsUrl = `/api/calls?${params}`;
  const refresh = useCallback(async () => {
    try {
      const since = rangeSince(range); const selectedCalls = new URLSearchParams(callsUrl.split('?')[1]); if (since) selectedCalls.set('since', since);
      const rangeQuery = since ? `?since=${encodeURIComponent(since)}` : '';
      const searchQuery = new URLSearchParams({ q: search.trim(), limit: '100' }); if (since) searchQuery.set('since', since);
      const [data, records, timeline] = await Promise.all([json<StatsResponse>(`/api/stats${rangeQuery}`), search.trim() ? json<{ results: { record: Call }[]; count: number }>(`/api/search?${searchQuery}`).then(r => r.results.map(x => x.record)) : json<Call[]>(`/api/calls?${selectedCalls}`), json<TimeSeries>(`/api/time-series${rangeQuery}`)]);
      setStats(data); setCalls(records); setSeries(timeline); setStatus(`Updated ${new Date().toLocaleTimeString()} — ${records.length} calls`);
    } catch (e) { setStatus(`Error: ${String(e)}`); }
  }, [callsUrl, search, range]);
  useEffect(() => { const timer = setTimeout(() => { void refresh(); }, search ? 300 : 0); return () => clearTimeout(timer); }, [refresh, search]);
  useEffect(() => { json<{ days: DailyStat[] }>('/api/heatmap?days=90').then(r => setDays(r.days)).catch(() => {}); }, []);
  const loadQuota = useCallback(() => { json<QuotaReading[]>('/api/accounts').then(setReadings).catch(e => setStatus(`Quota error: ${String(e)}`)); }, []);
  useEffect(() => { loadQuota(); const timer = setInterval(loadQuota, 30000); return () => clearInterval(timer); }, [loadQuota]);
  useEffect(() => { const since = rangeSince(range); if (tab === 'agents') json<{ agents: AgentStats[] }>(`/api/agents${since ? `?since=${encodeURIComponent(since)}` : ''}`).then(r => setAgents(r.agents)).catch(e => setStatus(String(e))); }, [tab, range]);
  useEffect(() => {
    const stream = new EventSource('/stream');
    stream.onmessage = event => { try { if (JSON.parse(event.data).provider === 'codex-proxy') loadQuota(); void refresh(); } catch { /* keep stream alive */ } };
    const fallback = setInterval(() => { if (stream.readyState !== EventSource.OPEN) void refresh(); }, 4000);
    return () => { stream.close(); clearInterval(fallback); };
  }, [refresh, loadQuota]);
  useEffect(() => { const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') setSelected(null); }; window.addEventListener('keydown', onKey); return () => window.removeEventListener('keydown', onKey); }, []);

  const indexedQuota = useMemo(() => indexQuota(readings), [readings]);
  const quotaById = useMemo(() => new Map(indexedQuota.map(q => [q.id, q])), [indexedQuota]);
  const ordered = useMemo(() => sort ? [...calls].sort((a, b) => { const av = sort.col === 'account' ? quotaById.get(a.id)?.account : a[sort.col]; const bv = sort.col === 'account' ? quotaById.get(b.id)?.account : b[sort.col]; const order = typeof av === 'number' && typeof bv === 'number' ? av - bv : String(av ?? '').localeCompare(String(bv ?? '')); return sort.asc ? order : -order; }) : calls, [calls, sort, quotaById]);
  const workflows = useMemo(() => { const map = new Map<string, { count: number; cost: number; priced: boolean }>(); for (const c of calls) if (c.workflow_id) { const w = map.get(c.workflow_id) || { count: 0, cost: 0, priced: false }; w.count++; if (c.cost_usd != null) { w.cost += c.cost_usd; w.priced = true; } map.set(c.workflow_id, w); } return map; }, [calls]);
  async function showDetail(id: string) { try { setSelected(await json<Call>(`/api/detail/${encodeURIComponent(id)}`)); } catch (e) { setStatus(String(e)); } }
  async function showWorkflow(id: string) { setTab('workflows'); setSelected(null); try { setWorkflow(await json<typeof workflow>(`/api/workflow/${encodeURIComponent(id)}`)); } catch (e) { setStatus(String(e)); } }
  async function exportCalls(format: ExportFormat) {
    try {
      const query = new URLSearchParams(params); query.set('bodies', 'true'); query.set('limit', '10000'); const since = rangeSince(range); if (since) query.set('since', since);
      const rows = await json<Call[]>(`/api/calls?${query}`);
      const text = formatExport(rows, format);
      const link = document.createElement('a'); link.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' })); link.download = `opentrace-export-${format}-${new Date().toISOString().slice(0, 10)}.${format === 'csv' ? 'csv' : 'jsonl'}`; link.click(); setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    } catch (e) { setStatus(`Export error: ${String(e)}`); }
  }
  const columns: [string, keyof Call | 'account' | 'quota'][] = [['id', 'id'], ['timestamp', 'timestamp'], ['model', 'model'], ['client', 'client'], ['provider', 'provider'], ['status', 'status_code'], ['account', 'account'], ['5h / 7d used', 'quota'], ['latency', 'latency_ms'], ['ttft', 'ttft_ms'], ['in', 'input_tokens'], ['out', 'output_tokens'], ['cost', 'cost_usd']];
  if (calls.some(c => c.agent_name)) columns.push(['agent', 'agent_name']);
  function cell(call: Call, col: (typeof columns)[number][1]) { const q = quotaById.get(call.id); switch (col) { case 'id': return call.id.slice(0, 8); case 'timestamp': { const seconds = Math.max(0, Math.floor((clock - Date.parse(call.timestamp)) / 1000)); return seconds < 60 ? `${seconds}s ago` : seconds < 3600 ? `${Math.floor(seconds / 60)}m ago` : seconds < 86400 ? `${Math.floor(seconds / 3600)}h ago` : `${Math.floor(seconds / 86400)}d ago`; } case 'account': return q?.account?.slice(0, 8) || 'Unknown'; case 'quota': return q ? `${quotaLabel(q, 'five')} / ${quotaLabel(q, 'week')}` : '—'; case 'latency_ms': case 'ttft_ms': return ms(call[col]); case 'cost_usd': return cost(call.cost_usd); default: return String(call[col] ?? '—'); } }
  return <><header><h1>[ OpenTrace ]</h1><nav><label>Time range <select aria-label="Time range" value={range} onChange={e => changeRange(e.target.value as Range)}>{ranges.map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label><button onClick={() => setTheme(theme === 'dark' ? 'light' : 'dark')}>{theme === 'dark' ? '☀' : '☾'}</button></nav></header>
    <div className="cards">
      <div className="card"><div className="section-label">Cost</div><strong>{shortCost(stats?.stats.priced_calls ? stats.stats.total_cost_usd : null)}</strong><div className="hint">Estimated API cost ({shortCost(stats?.stats.estimated_cost_usd)}) + Reported cost ({shortCost(stats?.stats.reported_cost_usd)})</div></div>
    </div>
    {series && stats && <TimeSeriesCharts series={series} theme={theme} stats={stats.stats} />}
    {stats && <Charts data={stats} calls={calls} theme={theme} />}
    <QuotaChart readings={indexedQuota} since={Date.parse(rangeSince(range) ?? '1970-01-01T00:00:00Z')} theme={theme} />
    <Heatmap days={days} />
    <details open><summary>By model</summary><div className="table-scroll"><table><thead><tr>{['Model', 'Calls', 'Input tokens', 'Output tokens', 'Cost', 'Avg ms'].map(h => <th key={h}>{h}</th>)}</tr></thead><tbody>{stats?.models.slice().sort((a, b) => (b.total_input_tokens + b.total_output_tokens) - (a.total_input_tokens + a.total_output_tokens)).map(m => <tr key={m.model}><td>{m.model}</td><td>{m.calls}</td><td>{m.total_input_tokens.toLocaleString()}</td><td>{m.total_output_tokens.toLocaleString()}</td><td>{cost(m.priced_calls ? m.total_cost_usd : null)}</td><td>{Math.round(m.avg_latency_ms).toLocaleString('en-US')}ms</td></tr>)}</tbody></table></div></details>
    <div className="tabs" role="tablist">{(['calls', 'accounts', 'agents', 'workflows'] as const).map(t => <button role="tab" aria-selected={tab === t} className={tab === t ? 'active' : ''} onClick={() => setTab(t)} key={t}>{t[0].toUpperCase() + t.slice(1)}</button>)}</div>
    {tab === 'accounts' && <Accounts readings={readings} />}
    {tab === 'calls' && <><div className="filters"><input aria-label="Search" placeholder="Search prompts, responses, models…" value={search} onChange={e => setSearch(e.target.value)} /><input aria-label="Filter model" placeholder="Filter model…" value={model} onChange={e => setModel(e.target.value)} /><input aria-label="Filter provider" placeholder="Filter provider…" value={provider} onChange={e => setProvider(e.target.value)} /><input aria-label="Filter agent" placeholder="Filter agent…" value={agent} onChange={e => setAgent(e.target.value)} /><label><input type="checkbox" checked={errors} onChange={e => setErrors(e.target.checked)} /> Errors only</label><select aria-label="Export" value="" onChange={e => { if (e.target.value) void exportCalls(e.target.value as ExportFormat); e.target.value = ''; }}><option value="">Export ▾</option><option value="jsonl">JSONL</option><option value="csv">CSV</option><option value="langfuse">Langfuse</option><option value="langsmith">LangSmith</option><option value="weave">W&amp;B Weave</option></select></div>
      <div className="table-scroll"><table className="calls"><thead><tr>{columns.map(([label, col]) => <th key={col} onClick={() => col !== 'quota' && setSort({ col, asc: sort?.col === col ? !sort.asc : false })}>{label}{sort?.col === col ? sort.asc ? ' ▲' : ' ▼' : ''}</th>)}</tr></thead><tbody>{ordered.map(c => <tr key={c.id} className={c.error || c.status_code >= 400 ? 'row-err' : ''} onClick={() => void showDetail(c.id)}>{columns.map(([, col]) => <td key={col} title={col === 'account' ? quotaById.get(c.id)?.account || '' : col === 'timestamp' ? time(c.timestamp) : col === 'id' ? 'Click to copy full ID' : undefined} onClick={col === 'id' ? e => { e.stopPropagation(); void navigator.clipboard?.writeText(c.id); } : undefined}>{cell(c, col)}</td>)}</tr>)}</tbody></table></div>
      {!search && calls.length >= limit && <button className="load-more" onClick={() => setLimit(limit + 100)}>Load more</button>}</>}
    {tab === 'agents' && <div className="table-scroll"><table><thead><tr>{['Agent', 'Calls', 'Cost', 'Avg ms', 'Errors'].map(h => <th key={h}>{h}</th>)}</tr></thead><tbody>{agents.map(a => <tr key={a.agent_name}><td><button className="link" onClick={() => { setAgent(a.agent_name); setTab('calls'); }}>{a.agent_name}</button></td><td>{a.calls}</td><td>{cost(a.priced_calls ? a.total_cost_usd : null)}</td><td>{ms(Math.round(a.avg_latency_ms))}</td><td>{a.errors ?? a.error_count}</td></tr>)}</tbody></table></div>}
    {tab === 'workflows' && <section>{workflows.size === 0 ? 'No workflows found.' : [...workflows].map(([id, w]) => <button className="workflow" key={id} onClick={() => void showWorkflow(id)}>{id} ({w.count} calls, {cost(w.priced ? w.cost : null)})</button>)}{workflow && <><h3>Workflow: {workflow.id} ({workflow.calls.length} calls, {cost(workflow.total_cost_usd)}, {ms(workflow.total_latency_ms)} total)</h3>{workflow.calls.map(c => <button key={c.id} className="workflow" onClick={() => void showDetail(c.id)}>{c.model} · {ms(c.latency_ms)} · {c.id.slice(0, 8)}</button>)}</>}</section>}
    <footer role="status">{status}</footer>
    {selected && <Detail call={selected} quota={quotaById.get(selected.id)} close={() => setSelected(null)} onAgent={name => { setSelected(null); setAgent(name); setTab('calls'); }} onWorkflow={id => void showWorkflow(id)} />}
  </>;
}
