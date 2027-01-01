import type { Call } from './types';

export type ExportFormat = 'jsonl' | 'csv' | 'langfuse' | 'langsmith' | 'weave';
const endTime = (r: Call) => new Date(new Date(r.timestamp).getTime() + r.latency_ms).toISOString();
function serialize(r: Call, format: ExportFormat): string {
  if (format === 'langfuse') return JSON.stringify({ batch: [{ id: crypto.randomUUID(), type: 'generation-create', body: {
    id: r.id, traceId: r.id, name: 'llm-call', startTime: r.timestamp, endTime: endTime(r), model: r.model,
    input: { messages: null }, output: null,
    usage: { input: r.input_tokens, output: r.output_tokens, total: r.input_tokens != null && r.output_tokens != null ? r.input_tokens + r.output_tokens : null },
    metadata: { provider: r.provider, endpoint: r.endpoint, status_code: r.status_code, cost_usd: r.cost_usd, latency_ms: r.latency_ms }, level: r.error ? 'ERROR' : 'DEFAULT',
  } }] });
  if (format === 'langsmith') return JSON.stringify({ id: r.id, name: 'llm-call', run_type: 'llm', inputs: { messages: null }, outputs: { output: null },
    start_time: new Date(r.timestamp).getTime(), end_time: new Date(endTime(r)).getTime(),
    extra: { model: r.model, provider: r.provider, input_tokens: r.input_tokens, output_tokens: r.output_tokens, cost_usd: r.cost_usd, status_code: r.status_code },
    error: r.error, session_name: 'opentrace', tags: ['opentrace', r.provider] });
  if (format === 'weave') return JSON.stringify({ calls: [{ id: r.id, op_name: 'llm_call', started_at: r.timestamp, ended_at: endTime(r),
    inputs: { model: r.model, messages: null }, output: null,
    summary: { usage: { [r.model]: { prompt_tokens: r.input_tokens || 0, completion_tokens: r.output_tokens || 0, total_tokens: (r.input_tokens || 0) + (r.output_tokens || 0), requests: 1 } } },
    attributes: { provider: r.provider, endpoint: r.endpoint, status_code: r.status_code, cost_usd: r.cost_usd, latency_ms: r.latency_ms } }] });
  return JSON.stringify(r);
}
export function formatExport(rows: Call[], format: ExportFormat): string {
  if (format !== 'csv') return rows.map(r => serialize(r, format)).join('\n');
  const fields = ['id', 'timestamp', 'provider', 'model', 'endpoint', 'status_code', 'latency_ms', 'ttft_ms', 'input_tokens', 'output_tokens', 'cost_usd', 'error'] as const;
  return [fields.join(','), ...rows.map(r => fields.map(f => `"${String(r[f] ?? '').replaceAll('"', '""')}"`).join(','))].join('\n');
}
