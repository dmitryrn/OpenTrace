export interface Call {
  id: string; timestamp: string; model: string; provider: string; client: string | null;
  endpoint: string; status_code: number; latency_ms: number; ttft_ms: number | null;
  input_tokens: number | null; output_tokens: number | null; cost_usd: number | null;
  error: string | null; agent_name: string | null; workflow_id: string | null;
  span_name: string | null; provider_request_id: string | null;
  request_body: string | null; response_body: string | null;
  capture: { method: string; streaming: boolean; usage_injected: boolean; incomplete: string | null; request_headers: unknown; response_headers: unknown; preview: string | null; usage: unknown } | null;
}
export interface QuotaWindow { used: number; reset: number }
export interface QuotaReading {
  id: string; seq: number; timestamp: string; account: string | null; model: string;
  input: number | null; output: number | null; cached: number | null;
  five: QuotaWindow | null; week: QuotaWindow | null;
  delta?: { five: number | null; week: number | null }; previous?: string; sameModel?: boolean;
}
export interface Stats {
  priced_calls: number; total_calls: number; total_cost_usd: number; avg_latency_ms: number;
  reported_cost_usd: number | null; estimated_cost_usd: number | null;
  error_count: number; calls_last_hour: number;
  total_input_tokens: number; total_output_tokens: number;
  cached_input_tokens: number | null; cache_reported_input_tokens: number;
}
export interface ModelStats { model: string; calls: number; priced_calls: number; total_cost_usd: number; total_input_tokens: number; total_output_tokens: number; avg_latency_ms: number; error_count: number }
export interface ProviderStats { provider: string; total_cost_usd: number; total_input_tokens: number; total_output_tokens: number }
export interface StatsResponse { stats: Stats; models: ModelStats[]; providers: ProviderStats[] }
export interface DailyStat { date: string; calls: number; cost_usd: number; priced_calls: number; error_count: number; input_tokens: number | null; output_tokens: number | null; cached_tokens: number | null }
export interface TimeBucket { start: number; calls: number; input_tokens: number | null; output_tokens: number | null }
export interface TimeSeries { bucket_seconds: number; start: number; end: number; buckets: TimeBucket[] }
export interface AgentStats { agent_name: string; calls: number; priced_calls: number; total_cost_usd: number; avg_latency_ms: number; errors: number; error_count: number }
