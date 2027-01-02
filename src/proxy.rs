use anyhow::Result;
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::Response,
    routing::{any, get},
    Router,
};
use bytes::Bytes;
use futures_util::StreamExt;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

use crate::capture;
use crate::store::{self, CallRecord};

/// Default maximum request body buffered in memory before forwarding upstream.
#[allow(dead_code)]
pub const DEFAULT_MAX_REQUEST_BODY_BYTES: usize = 16 * 1024 * 1024; // 16 MB

/// Default maximum non-streaming response body size stored in the database.
/// Larger bodies are forwarded to the client but not persisted.
#[allow(dead_code)]
pub const DEFAULT_MAX_STORED_RESPONSE_BYTES: usize = 10 * 1024 * 1024; // 10 MB

/// Default maximum raw SSE bytes accumulated in memory per streaming call.
/// Prevents OOM at high concurrency with large streaming responses.
#[allow(dead_code)]
pub const DEFAULT_MAX_ACCUMULATION_BYTES: usize = 4 * 1024 * 1024; // 4 MB

/// Records silently dropped due to the store channel being full.
/// Visible via `trace stats` when > 0.
pub static DROPPED_RECORDS: AtomicU64 = AtomicU64::new(0);

/// A single routing rule: requests whose path starts with `path` are forwarded
/// to `upstream` instead of the default.
#[derive(Clone, Debug)]
pub struct UpstreamRoute {
    pub path: String,
    pub upstream: Arc<String>,
}

#[derive(Clone)]
pub struct ProxyState {
    pub upstream: Arc<String>,
    /// Explicit label for all calls; absent means detect from the resolved upstream.
    pub provider: Option<String>,
    /// Path-prefix routing table — empty means all requests go to `upstream`.
    pub routes: Vec<UpstreamRoute>,
    pub client: reqwest::Client,
    /// Bounded sender — DB writes happen in a background task.
    pub store_tx: mpsc::Sender<CallRecord>,
    pub verbose: bool,
    /// When true, request bodies (prompts) are not stored in the database.
    pub no_request_bodies: bool,
    /// Top-level JSON keys whose values are replaced with "[REDACTED]" before
    /// storing.  Forwarded traffic is never modified.
    pub redact_fields: Vec<String>,
    /// Configurable body size limits (use DEFAULT_* constants when not set).
    pub max_request_body_bytes: usize,
    pub max_stored_response_bytes: usize,
    pub max_accumulation_bytes: usize,
}

fn provider_label(upstream: &str, override_label: Option<&str>) -> String {
    override_label
        .map(str::to_owned)
        .unwrap_or_else(|| capture::detect_provider(upstream))
}

pub fn router(state: ProxyState, api: Option<Router>) -> Router {
    let proxy = Router::new()
        .route(
            "/health",
            get(|| async {
                Response::builder()
                    .header("Content-Type", "application/json")
                    .header("Access-Control-Allow-Origin", "*")
                    .body(Body::from(format!(
                        r#"{{"status":"ok","version":"{}"}}"#,
                        env!("CARGO_PKG_VERSION")
                    )))
                    .unwrap()
            }),
        )
        .route("/*path", any(handle))
        .route("/", any(handle))
        .with_state(state);

    if let Some(api_router) = api {
        // API routes (/_trace/*) take priority — merge before the proxy fallback.
        api_router.merge(proxy)
    } else {
        proxy
    }
}

/// Send a record to the DB writer task, incrementing the dropped counter if
/// the channel is full.  Non-blocking so hot request paths are never stalled.
fn try_store(store_tx: &mpsc::Sender<CallRecord>, record: CallRecord, verbose: bool) {
    match store_tx.try_send(record) {
        Ok(()) => {}
        Err(e) => {
            DROPPED_RECORDS.fetch_add(1, Ordering::Relaxed);
            if verbose {
                eprintln!("[trace] db write dropped (channel full): {e}");
            }
        }
    }
}

// Header names are public metadata; credential values must never enter storage.
fn stored_headers(headers: &HeaderMap) -> serde_json::Value {
    let mut result = serde_json::Map::new();
    for name in headers.keys() {
        let key = name.as_str();
        let opencode_attribution = matches!(key, "x-opencode-session-id" | "x-opencode-project");
        let sensitive = !opencode_attribution
            && (key.contains("auth")
                || key.contains("cookie")
                || key.contains("credential")
                || key.contains("session")
                || key.contains("api-key")
                || key.contains("api_key")
                || key.contains("token")
                || key.contains("secret")
                || key.contains("key")
                || key.contains("signature")
                || key.contains("password")
                || matches!(
                    key,
                    "location" | "referer" | "link" | "baggage" | "tracestate"
                ));
        let values: Vec<String> = headers
            .get_all(name)
            .iter()
            .map(|value| {
                if sensitive
                    || value.is_sensitive()
                    || value
                        .to_str()
                        .map(|v| {
                            let value = v.trim_start().to_ascii_lowercase();
                            value.starts_with("bearer ")
                                || value.starts_with("basic ")
                                || value.starts_with("sk-")
                        })
                        .unwrap_or(false)
                {
                    "[REDACTED]".to_string()
                } else {
                    value
                        .to_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|_| "[non-UTF8 header]".to_string())
                }
            })
            .collect();
        result.insert(key.to_string(), serde_json::json!(values));
    }
    serde_json::Value::Object(result)
}

/// Return the product name from a User-Agent header, such as `opencode` from
/// `opencode/latest/2.6.7/cli`.
fn user_agent_product(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("user-agent")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_whitespace().next())
        .map(|value| value.split('/').next().unwrap_or(value))
        .filter(|value| !value.is_empty())
}

/// OpenCode identifies its model requests with OpenCode-specific headers. The
/// User-Agent supplies the application name; x-opencode-client is only the
/// surface name (`cli`).
fn is_opencode_request(headers: &HeaderMap) -> bool {
    headers.contains_key("x-opencode-session-id")
        || headers.contains_key("x-opencode-project")
        || headers.contains_key("x-opencode-client")
        || user_agent_product(headers)
            .is_some_and(|product| product.eq_ignore_ascii_case("opencode"))
}

/// Derive the client label from request headers rather than an application tag.
fn derive_client(headers: &HeaderMap) -> Option<String> {
    if is_opencode_request(headers) {
        Some("opencode".to_string())
    } else {
        user_agent_product(headers).map(str::to_owned)
    }
}

fn extract_usage_json(body: &str, streaming: bool) -> Option<serde_json::Value> {
    let usage = |value: &serde_json::Value| {
        value
            .get("usage")
            .or_else(|| value.pointer("/response/usage"))
            .or_else(|| value.pointer("/message/usage"))
            .filter(|v| v.is_object())
            .cloned()
    };
    if !streaming {
        return serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| usage(&v));
    }
    let mut merged = serde_json::Map::new();
    for line in body.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(data.trim()) {
                if let Some(serde_json::Value::Object(fields)) = usage(&value) {
                    merged.extend(fields);
                }
            }
        }
    }
    if merged.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(merged))
    }
}

fn reported_cost(usage: Option<&serde_json::Value>, provider: &str) -> Option<f64> {
    if provider != "openrouter" {
        return None;
    }
    usage?
        .get("cost")?
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

/// Return the upstream URL to use for this request path.
/// Evaluates routes in insertion order; first prefix match wins.
/// Falls back to `default` when no route matches or the table is empty.
///
/// Matching rules (same logic used in the shadowing-detection pass):
/// - The literal `"/"` route matches every path (catch-all).
/// - An exact match always wins.
/// - A prefix match only wins when the next character after the prefix is `'/'`,
///   preventing `/v1/messages` from accidentally matching `/v1/messages2`.
fn resolve_upstream<'a>(
    default: &'a Arc<String>,
    routes: &'a [UpstreamRoute],
    path: &str,
) -> &'a Arc<String> {
    for route in routes {
        let p = route.path.as_str();
        if p == "/" || path == p || (path.starts_with(p) && path[p.len()..].starts_with('/')) {
            return &route.upstream;
        }
    }
    default
}

/// Extract distributed trace identifiers from incoming request headers.
///
/// Priority order:
/// 1. W3C `traceparent` header: `00-{32hex}-{16hex}-{2hex}`
///    → trace_id = field[1] (the 32-char trace identifier)
///    → parent_id = field[2] (the 16-char parent span identifier)
/// 2. `x-trace-id` or `x-b3-traceid` (Zipkin/B3) → trace_id only
/// 3. `x-parent-span-id` → parent_id only
///
/// Returns (trace_id, parent_id), both Option<String>.
fn extract_trace_ids(headers: &HeaderMap) -> (Option<String>, Option<String>) {
    // Try W3C traceparent first: "00-{trace_id}-{parent_id}-{flags}"
    if let Some(val) = headers.get("traceparent").and_then(|v| v.to_str().ok()) {
        let parts: Vec<&str> = val.splitn(4, '-').collect();
        if parts.len() == 4 {
            return (Some(parts[1].to_string()), Some(parts[2].to_string()));
        }
    }

    // Fallback: individual headers
    let trace_id = headers
        .get("x-trace-id")
        .or_else(|| headers.get("x-b3-traceid"))
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    let parent_id = headers
        .get("x-parent-span-id")
        .or_else(|| headers.get("x-b3-parentspanid"))
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    (trace_id, parent_id)
}

/// Add CORS headers for browser clients using the proxy from another origin.
fn add_cors_headers(builder: axum::http::response::Builder) -> axum::http::response::Builder {
    builder
        .header("Access-Control-Allow-Origin", "*")
        .header(
            "Access-Control-Allow-Headers",
            "Authorization, Content-Type, x-api-key, anthropic-version, x-trace-tag, x-trace-agent, x-trace-workflow, x-trace-span",
        )
        .header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
}

async fn handle(
    State(state): State<ProxyState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Result<Response<Body>, StatusCode> {
    // Handle CORS preflight immediately — no upstream contact needed.
    if method == Method::OPTIONS {
        let resp = add_cors_headers(Response::builder().status(200))
            .body(Body::empty())
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        return Ok(resp);
    }

    let id = Uuid::new_v4().to_string();
    let start = std::time::Instant::now();
    let timestamp = store::now_iso();
    // Store only the path in the DB; query strings may contain sensitive tokens.
    let endpoint = uri.path().to_string();
    let verbose = state.verbose;
    let no_request_bodies = state.no_request_bodies;
    let mut detail = Box::new(store::HttpCapture {
        method: method.to_string(),
        request_headers: stored_headers(&headers),
        ..Default::default()
    });
    let redact_fields = state.redact_fields.clone();
    let upstream = resolve_upstream(&state.upstream, &state.routes, uri.path()).clone();
    let client = state.client.clone();
    let store_tx = state.store_tx.clone();
    let provider = provider_label(&upstream, state.provider.as_deref());
    let (trace_id, parent_id) = extract_trace_ids(&headers);
    let is_opencode = is_opencode_request(&headers);
    let client_name = derive_client(&headers);

    // Multi-agent orchestration headers — consumed by the proxy, stored in DB,
    // never forwarded upstream.
    let agent_name = headers
        .get("x-trace-agent")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let workflow_id = headers
        .get("x-trace-workflow")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let span_name = headers
        .get("x-trace-span")
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    let max_request_body = state.max_request_body_bytes;
    let max_stored_response = state.max_stored_response_bytes;
    let max_accumulation = state.max_accumulation_bytes;

    // Read and buffer request body.
    let req_bytes = axum::body::to_bytes(body, max_request_body)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;

    // Avoid to_vec() — read directly from the Bytes buffer.
    let req_str = match std::str::from_utf8(&req_bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            if verbose {
                eprintln!("[trace] warning: request body is not UTF-8");
            }
            detail.incomplete = Some("Non-UTF-8 request omitted".into());
            String::new()
        }
    };

    // Single parse extracts both model and streaming flag.
    let (model, streaming) = capture::extract_request_info(&req_str);
    // Preserve only the service-tier setting even when prompt bodies are omitted.
    let pricing_request = serde_json::from_str::<serde_json::Value>(&req_str)
        .ok()
        .and_then(|v| v.get("service_tier").cloned())
        .map(|tier| serde_json::json!({"service_tier": tier}).to_string())
        .unwrap_or_default();

    // Skip recording non-LLM requests: GET health checks, empty bodies, etc.
    // These produce "unknown" model noise in the database.
    let is_llm_call = model != "unknown" || !req_bytes.is_empty();

    // Inject `stream_options: {"include_usage": true}` into streaming requests
    // so providers (OpenAI, Ollama, etc.) include token usage in SSE chunks.
    // The original body is never modified for storage — only the forwarded copy.
    let forwarded_bytes = if streaming && is_llm_call {
        match serde_json::from_str::<serde_json::Value>(&req_str) {
            Ok(mut v) => {
                if v.pointer("/stream_options/include_usage").is_some()
                    || v.get("stream_options").is_some_and(|s| !s.is_object())
                {
                    req_bytes.clone()
                } else {
                    if let Some(obj) = v.as_object_mut() {
                        let so = obj
                            .entry("stream_options")
                            .or_insert_with(|| serde_json::json!({}));
                        if let Some(so_obj) = so.as_object_mut() {
                            so_obj
                                .entry("include_usage")
                                .or_insert(serde_json::json!(true));
                        }
                    }
                    match serde_json::to_vec(&v) {
                        Ok(bytes) => Bytes::from(bytes),
                        Err(_) => req_bytes.clone(), // fallback: forward original
                    }
                }
            }
            Err(_) => req_bytes.clone(), // not valid JSON, forward as-is
        }
    } else {
        req_bytes.clone()
    };

    // Pre-compute the stored request body: apply field redaction (if configured)
    // and respect the no_request_bodies flag.  Forwarded bytes are never modified.
    let redacted_req_body: Option<String> =
        if no_request_bodies || !is_llm_call || detail.incomplete.is_some() {
            None
        } else {
            Some(capture::redact_json_fields(&req_str, &redact_fields))
        };
    // OpenCode stores the conversation itself. Keep parsing its request in
    // memory for metadata and usage correlation, but avoid duplicating the
    // prompt in OpenTrace's database.
    let stored_req_body = if is_opencode {
        None
    } else {
        redacted_req_body.clone()
    };
    detail.usage_injected = forwarded_bytes != req_bytes;

    // Compute the prompt hash from the redacted request, even when the body is
    // not persisted for OpenCode.
    let prompt_hash = redacted_req_body
        .as_deref()
        .and_then(capture::extract_prompt_hash);

    // Build upstream URL — include query string so params like ?limit=10 are forwarded.
    let upstream_url = {
        let mut url = format!("{}{}", upstream.trim_end_matches('/'), uri.path());
        if let Some(q) = uri.query() {
            url.push('?');
            url.push_str(q);
        }
        url
    };

    // Forward headers, skipping hop-by-hop and privacy-sensitive headers.
    //
    // Hop-by-hop (RFC 7230 §6.1): must not be forwarded.
    // Proxy credentials: proxy-authorization must not reach upstream (it is for
    //   the proxy, not the origin server).
    // Network topology: x-forwarded-for / x-real-ip / forwarded expose the
    //   client's internal IP to the upstream LLM provider — strip them.
    let mut req_builder = client
        .request(method.clone(), &upstream_url)
        .body(forwarded_bytes);

    for (name, value) in &headers {
        let n = name.as_str().to_lowercase();
        if matches!(
            n.as_str(),
            // Standard hop-by-hop headers
            "host" | "connection" | "transfer-encoding" | "content-length"
            | "te" | "trailers" | "upgrade" | "keep-alive"
            // Proxy credentials — must not reach the origin server
            | "proxy-authorization" | "proxy-connection"
            // Internal network topology — must not leak to LLM providers
            | "x-forwarded-for" | "x-real-ip" | "forwarded"
            // Tagging header — consumed by the proxy, not forwarded upstream
            | "x-trace-tag"
            // Multi-agent orchestration headers — consumed, not forwarded
            | "x-trace-agent" | "x-trace-workflow" | "x-trace-span"
        ) {
            continue;
        }
        req_builder = req_builder.header(name, value);
    }

    if verbose {
        // Redact query string in the log line — it may contain API keys
        // (e.g. Google Gemini uses ?key=AIza...).
        let logged_url = match upstream_url.find('?') {
            Some(i) => format!("{}?[redacted]", &upstream_url[..i]),
            None => upstream_url.clone(),
        };
        eprintln!(
            "[trace] → {} {} (model={}, stream={})",
            method, logged_url, model, streaming
        );
    }

    let upstream_resp = match req_builder.send().await {
        Ok(r) => r,
        Err(e) => {
            if is_llm_call {
                let latency_ms = start.elapsed().as_millis() as u64;
                let record = CallRecord {
                    id,
                    timestamp,
                    provider,
                    model,
                    endpoint,
                    status_code: 0,
                    latency_ms,
                    ttft_ms: None,
                    input_tokens: None,
                    output_tokens: None,
                    cost_usd: None,
                    request_body: stored_req_body,
                    response_body: None,
                    error: Some(e.without_url().to_string()),
                    provider_request_id: None,
                    trace_id: trace_id.clone(),
                    parent_id: parent_id.clone(),
                    prompt_hash: prompt_hash.clone(),
                    tags: client_name.clone(),
                    agent_name: agent_name.clone(),
                    workflow_id: workflow_id.clone(),
                    span_name: span_name.clone(),
                    capture: Some(detail),
                };
                try_store(&store_tx, record, verbose);
            }
            // Return a 502 with CORS headers so browser clients receive a proper
            // error response rather than an opaque network failure.
            let resp = add_cors_headers(Response::builder().status(StatusCode::BAD_GATEWAY))
                .body(Body::empty())
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return Ok(resp);
        }
    };

    let status = upstream_resp.status();
    let resp_headers = upstream_resp.headers().clone();
    detail.response_headers = Some(stored_headers(&resp_headers));

    // Extract provider's request-id for support-ticket correlation.
    let provider_request_id = resp_headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    // Trust the upstream Content-Type over the request's `stream` flag.
    // Some APIs return SSE even when the flag was false, or vice versa.
    let upstream_streaming = resp_headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.contains("text/event-stream"))
        .unwrap_or(streaming);

    // Build response, skipping hop-by-hop headers.
    let mut builder = Response::builder().status(status.as_u16());
    for (k, v) in &resp_headers {
        let n = k.as_str().to_lowercase();
        if matches!(
            n.as_str(),
            "connection" | "transfer-encoding" | "keep-alive"
        ) {
            continue;
        }
        builder = builder.header(k, v);
    }
    // Retain CORS headers for browser clients using the proxy from another origin.
    builder = add_cors_headers(builder);

    if upstream_streaming {
        detail.streaming = true;
        let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(1024);

        // Clone stored_req_body for the spawned closure (error path already
        // consumed the original via early return above).
        let req_body_for_spawn = stored_req_body;
        let trace_id_for_spawn = trace_id.clone();
        let parent_id_for_spawn = parent_id.clone();
        let prompt_hash_for_spawn = prompt_hash.clone();
        let client_for_spawn = client_name.clone();
        let agent_name_for_spawn = agent_name.clone();
        let workflow_id_for_spawn = workflow_id.clone();
        let span_name_for_spawn = span_name.clone();

        tokio::spawn(async move {
            // Accumulate all chunks (cheap: Bytes::clone increments Arc refcount)
            // up to max_accumulation to prevent OOM on huge responses.
            // All chunks are still forwarded to the client regardless of cap.
            let mut accumulated: Vec<Bytes> = Vec::new();
            let mut accumulated_bytes: usize = 0;
            let mut overflow = false;
            let mut ttft_ms: Option<u64> = None;
            let mut stream = upstream_resp.bytes_stream();

            while let Some(chunk_result) = stream.next().await {
                match chunk_result {
                    Ok(chunk) => {
                        // Capture time-to-first-token on the first non-empty chunk.
                        if ttft_ms.is_none() && !chunk.is_empty() {
                            ttft_ms = Some(start.elapsed().as_millis() as u64);
                        }

                        if !overflow {
                            let chunk_len = chunk.len();
                            if accumulated_bytes + chunk_len <= max_accumulation {
                                accumulated.push(chunk.clone()); // cheap: Arc refcount bump
                                accumulated_bytes += chunk_len;
                            } else {
                                overflow = true;
                                accumulated
                                    .push(chunk.slice(..max_accumulation - accumulated_bytes));
                                detail.incomplete =
                                    Some(format!("Stream truncated at {max_accumulation} bytes"));
                                // Stop accumulating but keep forwarding to the client.
                            }
                        }

                        if tx.send(Ok(chunk)).await.is_err() {
                            detail
                                .incomplete
                                .get_or_insert_with(|| "Client disconnected".into());
                            break; // client disconnected
                        }
                    }
                    Err(e) => {
                        detail
                            .incomplete
                            .get_or_insert_with(|| "Upstream stream interrupted".into());
                        let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                        break;
                    }
                }
            }

            let latency_ms = start.elapsed().as_millis() as u64;
            let accumulated = [Bytes::from(accumulated.concat())];
            let raw_text = String::from_utf8_lossy(&accumulated[0]);
            detail.usage = extract_usage_json(&raw_text, true);
            crate::pricing::attach_tiers(&mut detail.usage, &pricing_request, &raw_text);
            let cost_usd = reported_cost(detail.usage.as_ref(), &provider);
            if matches!(raw_text, std::borrow::Cow::Owned(_)) {
                detail
                    .incomplete
                    .get_or_insert_with(|| "Invalid UTF-8 replaced".into());
            }
            let response_body = if is_opencode {
                None
            } else {
                Some(raw_text.into_owned())
            };
            let (input_tokens, output_tokens) = detail
                .usage
                .as_ref()
                .and_then(capture::usage_counts)
                .map(|(i, o)| (Some(i), Some(o)))
                .unwrap_or((None, None));

            if verbose {
                eprintln!(
                    "[trace] ← {} {}ms ttft={:?}ms in={:?} out={:?} cost=${:.6}",
                    status.as_u16(),
                    latency_ms,
                    ttft_ms,
                    input_tokens,
                    output_tokens,
                    cost_usd.unwrap_or(0.0)
                );
            }

            let record = CallRecord {
                id,
                timestamp,
                provider,
                model,
                endpoint,
                status_code: status.as_u16(),
                latency_ms,
                ttft_ms,
                input_tokens,
                output_tokens,
                cost_usd,
                request_body: req_body_for_spawn,
                response_body,
                error: None,
                provider_request_id,
                trace_id: trace_id_for_spawn,
                parent_id: parent_id_for_spawn,
                prompt_hash: prompt_hash_for_spawn,
                tags: client_for_spawn,
                agent_name: agent_name_for_spawn,
                workflow_id: workflow_id_for_spawn,
                span_name: span_name_for_spawn,
                capture: Some(detail),
            };
            try_store(&store_tx, record, verbose);
        });

        let stream_body = Body::from_stream(ReceiverStream::new(rx));
        Ok(builder
            .body(stream_body)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?)
    } else {
        let resp_bytes = upstream_resp
            .bytes()
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        let latency_ms = start.elapsed().as_millis() as u64;
        // For non-streaming, TTFT equals total latency — the full response IS
        // the first (and only) delivery of tokens.
        let ttft_ms = Some(latency_ms);

        // Only parse and store the body if it's within a reasonable size.
        // Very large binary responses are forwarded but not persisted.
        let response_text = if resp_bytes.len() > max_stored_response {
            detail.incomplete = Some("Response exceeded storage limit".into());
            if verbose {
                eprintln!("[trace] warning: response body ({} bytes) exceeds storage limit, body not stored",
                    resp_bytes.len());
            }
            None
        } else {
            match std::str::from_utf8(&resp_bytes) {
                Ok(s) => Some(s.to_string()),
                Err(_) => {
                    detail.incomplete = Some("Non-UTF-8 response omitted".into());
                    if verbose {
                        eprintln!("[trace] warning: response body is not UTF-8");
                    }
                    None
                }
            }
        };
        detail.usage = response_text
            .as_deref()
            .and_then(|s| extract_usage_json(s, false));
        crate::pricing::attach_tiers(
            &mut detail.usage,
            &pricing_request,
            response_text.as_deref().unwrap_or_default(),
        );
        let resp_str = if is_opencode { None } else { response_text };
        let (input_tokens, output_tokens) = detail
            .usage
            .as_ref()
            .and_then(capture::usage_counts)
            .map(|(i, o)| (Some(i), Some(o)))
            .unwrap_or_default();
        let cost_usd = reported_cost(detail.usage.as_ref(), &provider);

        if verbose {
            eprintln!(
                "[trace] ← {} {}ms in={:?} out={:?} cost=${:.6}",
                status.as_u16(),
                latency_ms,
                input_tokens,
                output_tokens,
                cost_usd.unwrap_or(0.0)
            );
        }

        if is_llm_call {
            let record = CallRecord {
                id,
                timestamp,
                provider,
                model,
                endpoint,
                status_code: status.as_u16(),
                latency_ms,
                ttft_ms,
                input_tokens,
                output_tokens,
                cost_usd,
                request_body: stored_req_body,
                response_body: resp_str,
                error: None,
                provider_request_id,
                trace_id,
                parent_id,
                prompt_hash,
                tags: client_name,
                agent_name,
                workflow_id,
                span_name,
                capture: Some(detail),
            };
            try_store(&store_tx, record, verbose);
        }

        Ok(builder
            .body(Body::from(resp_bytes))
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn provider_override_takes_precedence_over_detected_upstream() {
        assert_eq!(
            super::provider_label("https://api.openai.com", Some("allmodels")),
            "allmodels"
        );
        assert_eq!(
            super::provider_label("https://api.openai.com", None),
            "openai"
        );
        assert_eq!(
            super::provider_label("https://api.allmodels.io", None),
            "unknown"
        );
    }
    use super::*;

    #[test]
    fn captured_headers_redact_credentials() {
        let mut headers = HeaderMap::new();
        for key in [
            "authorization",
            "x-api-key",
            "cookie",
            "set-cookie",
            "x-auth-token",
            "x-client-secret",
        ] {
            headers.insert(key, "sensitive-value".parse().unwrap());
        }
        headers.insert("content-type", "application/json".parse().unwrap());
        let saved = stored_headers(&headers).to_string();
        assert!(!saved.contains("sensitive-value"));
        assert!(saved.contains("[REDACTED]"));
        assert!(saved.contains("application/json"));
    }

    #[test]
    fn captured_headers_keep_opencode_attribution() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-opencode-session-id",
            "ses_0123456789abcdef0123456789".parse().unwrap(),
        );
        headers.insert("x-opencode-project", "global".parse().unwrap());

        let saved = stored_headers(&headers).to_string();
        assert!(saved.contains("ses_0123456789abcdef0123456789"));
        assert!(saved.contains("global"));
        assert!(!saved.contains("[REDACTED]"));
    }

    #[test]
    fn opencode_client_is_derived_from_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("user-agent", "opencode/latest/2.6.7/cli".parse().unwrap());
        headers.insert("x-opencode-client", "cli".parse().unwrap());
        assert!(is_opencode_request(&headers));
        assert_eq!(derive_client(&headers).as_deref(), Some("opencode"));

        let mut fallback = HeaderMap::new();
        fallback.insert(
            "x-opencode-session-id",
            "ses_0123456789abcdef0123456789".parse().unwrap(),
        );
        assert!(is_opencode_request(&fallback));
        assert_eq!(derive_client(&fallback).as_deref(), Some("opencode"));
    }

    #[test]
    fn captured_usage_keeps_reported_cost_and_breakdowns() {
        let sse = "data: {\"usage\":{\"prompt_tokens\":10,\"cost\":0.001,\"prompt_tokens_details\":{\"cached_tokens\":4}}}\n\ndata: [DONE]\n";
        let usage = extract_usage_json(sse, true).unwrap();
        assert_eq!(reported_cost(Some(&usage), "openrouter"), Some(0.001));
        assert_eq!(reported_cost(Some(&usage), "codex-proxy"), None);
        assert_eq!(usage["prompt_tokens_details"]["cached_tokens"], 4);
        let zero = extract_usage_json(r#"{"usage":{"cost":0}}"#, false).unwrap();
        assert_eq!(reported_cost(Some(&zero), "openrouter"), Some(0.0));
    }

    fn route(path: &str, upstream: &str) -> UpstreamRoute {
        UpstreamRoute {
            path: path.to_string(),
            upstream: Arc::new(upstream.to_string()),
        }
    }

    #[test]
    fn resolve_upstream_empty_routes_always_default() {
        let default = Arc::new("https://api.openai.com".to_string());
        let result = resolve_upstream(&default, &[], "/v1/chat/completions");
        assert_eq!(result.as_str(), "https://api.openai.com");
    }

    #[test]
    fn resolve_upstream_matching_route_takes_precedence() {
        let default = Arc::new("https://api.openai.com".to_string());
        let routes = vec![route("/v1/messages", "https://api.anthropic.com")];
        let result = resolve_upstream(&default, &routes, "/v1/messages");
        assert_eq!(result.as_str(), "https://api.anthropic.com");
    }

    #[test]
    fn resolve_upstream_non_matching_path_uses_default() {
        let default = Arc::new("https://api.openai.com".to_string());
        let routes = vec![route("/v1/messages", "https://api.anthropic.com")];
        let result = resolve_upstream(&default, &routes, "/v1/chat/completions");
        assert_eq!(result.as_str(), "https://api.openai.com");
    }

    #[test]
    fn resolve_upstream_first_match_wins() {
        let default = Arc::new("https://default.example.com".to_string());
        let routes = vec![
            route("/v1", "https://first.example.com"),
            route("/v1/messages", "https://second.example.com"),
        ];
        // /v1 is listed first and is a prefix of /v1/messages → first wins
        let result = resolve_upstream(&default, &routes, "/v1/messages");
        assert_eq!(result.as_str(), "https://first.example.com");
    }

    #[test]
    fn resolve_upstream_subpath_matches_prefix() {
        let default = Arc::new("https://api.openai.com".to_string());
        let routes = vec![route("/v1/messages", "https://api.anthropic.com")];
        let result = resolve_upstream(&default, &routes, "/v1/messages/stream");
        assert_eq!(result.as_str(), "https://api.anthropic.com");
    }

    #[test]
    fn resolve_upstream_root_matches_all() {
        let default = Arc::new("https://api.openai.com".to_string());
        let routes = vec![route("/", "https://api.anthropic.com")];
        let result = resolve_upstream(&default, &routes, "/v1/chat/completions");
        assert_eq!(result.as_str(), "https://api.anthropic.com");
    }

    #[test]
    fn resolve_upstream_no_boundary_bleed_to_sibling() {
        // /v1/messages must NOT match /v1/messages2 — no segment boundary after prefix.
        let default = Arc::new("https://api.openai.com".to_string());
        let routes = vec![route("/v1/messages", "https://api.anthropic.com")];
        let result = resolve_upstream(&default, &routes, "/v1/messages2");
        assert_eq!(
            result.as_str(),
            "https://api.openai.com",
            "/v1/messages should not match /v1/messages2 — no path-segment boundary"
        );
    }

    #[test]
    fn resolve_upstream_slash_terminated_route_does_not_match_sibling() {
        // /v1 must NOT match /v1-legacy — hyphen is not a path separator.
        let default = Arc::new("https://default.example.com".to_string());
        let routes = vec![route("/v1", "https://routed.example.com")];
        // /v1/anything DOES match (segment boundary present)
        assert_eq!(
            resolve_upstream(&default, &routes, "/v1/chat").as_str(),
            "https://routed.example.com"
        );
        // /v1-legacy does NOT match (no boundary at position 3)
        assert_eq!(
            resolve_upstream(&default, &routes, "/v1-legacy").as_str(),
            "https://default.example.com"
        );
    }

    #[test]
    fn extract_trace_ids_w3c_traceparent() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "traceparent",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
                .parse()
                .unwrap(),
        );
        let (trace_id, parent_id) = extract_trace_ids(&headers);
        assert_eq!(
            trace_id.as_deref(),
            Some("4bf92f3577b34da6a3ce929d0e0e4736")
        );
        assert_eq!(parent_id.as_deref(), Some("00f067aa0ba902b7"));
    }

    #[test]
    fn extract_trace_ids_x_trace_id_fallback() {
        let mut headers = HeaderMap::new();
        headers.insert("x-trace-id", "my-trace-123".parse().unwrap());
        let (trace_id, parent_id) = extract_trace_ids(&headers);
        assert_eq!(trace_id.as_deref(), Some("my-trace-123"));
        assert!(parent_id.is_none());
    }

    #[test]
    fn extract_trace_ids_empty_headers() {
        let headers = HeaderMap::new();
        let (trace_id, parent_id) = extract_trace_ids(&headers);
        assert!(trace_id.is_none());
        assert!(parent_id.is_none());
    }

    #[test]
    fn extract_trace_ids_b3_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-b3-traceid", "abc123".parse().unwrap());
        headers.insert("x-b3-parentspanid", "def456".parse().unwrap());
        let (trace_id, parent_id) = extract_trace_ids(&headers);
        assert_eq!(trace_id.as_deref(), Some("abc123"));
        assert_eq!(parent_id.as_deref(), Some("def456"));
    }

    #[test]
    fn resolve_upstream_multiple_routes_correct_dispatch() {
        let default = Arc::new("https://default.example.com".to_string());
        let routes = vec![
            route("/v1/messages", "https://anthropic.example.com"),
            route("/v1/chat", "https://openai.example.com"),
        ];
        assert_eq!(
            resolve_upstream(&default, &routes, "/v1/messages").as_str(),
            "https://anthropic.example.com"
        );
        assert_eq!(
            resolve_upstream(&default, &routes, "/v1/chat/completions").as_str(),
            "https://openai.example.com"
        );
        assert_eq!(
            resolve_upstream(&default, &routes, "/v1/embeddings").as_str(),
            "https://default.example.com"
        );
    }
}
