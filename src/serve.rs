//! `trace serve` — local web dashboard.
//!
//! Spins up a standalone axum HTTP server that reads from the existing
//! `~/.trace/trace.db` and exposes:
//!
//! - `GET /`              — Dashboard built assets read from disk
//! - `GET /stream`        — Server-Sent Events stream of new CallRecords (real-time)
//! - `GET /api/calls`     — `Vec<CallRecord>` JSON (supports filters)
//! - `GET /api/stats`     — `{ stats: Stats, models: Vec<ModelStats> }` JSON
//! - `GET /api/search`    — FTS5 full-text search over prompts + responses
//! - `GET /api/heatmap`   — Daily cost/call aggregates for the heatmap

use anyhow::Result;
use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::get,
    Json, Router,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;

use crate::store::{
    AgentStats, CallRecord, DailyStat, ModelStats, ProviderStats, QueryFilter, SearchResult, Stats,
    Store, TimeBucket,
};

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ServeState {
    store: Arc<Mutex<Store>>,
    dashboard_dir: PathBuf,
    /// Broadcast sender — background poller pushes new CallRecords here;
    /// /stream SSE handlers subscribe to receive them.
    event_tx: broadcast::Sender<CallRecord>,
}

// ---------------------------------------------------------------------------
// API types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct CallsQuery {
    bodies: Option<bool>,
    limit: Option<usize>,
    model: Option<String>,
    provider: Option<String>,
    agent: Option<String>,
    workflow: Option<String>,
    errors: Option<bool>,
    since: Option<String>,
    until: Option<String>,
}

#[derive(Serialize)]
struct StatsResponse {
    stats: Stats,
    models: Vec<ModelStats>,
    providers: Vec<ProviderStats>,
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<usize>,
    since: Option<String>,
}

#[derive(Deserialize)]
struct RangeQuery {
    since: Option<String>,
}

#[derive(Deserialize)]
struct HeatmapQuery {
    days: Option<u32>,
}

#[derive(Serialize)]
struct SearchResponse {
    results: Vec<SearchResult>,
    count: usize,
}

#[derive(Serialize)]
struct HeatmapResponse {
    days: Vec<DailyStat>,
}

#[derive(Serialize)]
struct TimeSeriesResponse {
    bucket_seconds: i64,
    start: i64,
    end: i64,
    buckets: Vec<TimeBucket>,
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

fn router(state: ServeState) -> Router {
    Router::new()
        .route("/", get(dashboard_handler))
        .route("/assets/:file", get(asset_handler))
        .route("/stream", get(stream_handler))
        .route("/api/calls", get(api_calls_handler))
        .route("/api/accounts", get(api_accounts_handler))
        .route("/api/stats", get(api_stats_handler))
        .route("/api/time-series", get(api_time_series_handler))
        .route("/api/search", get(api_search_handler))
        .route("/api/heatmap", get(api_heatmap_handler))
        .route("/api/detail/:id", get(api_detail_handler))
        .route("/api/workflow/:id", get(api_workflow_handler))
        .route("/api/agents", get(api_agents_handler))
        .with_state(state)
}

async fn api_time_series_handler(
    State(state): State<ServeState>,
    Query(range): Query<RangeQuery>,
) -> Result<Json<TimeSeriesResponse>, StatusCode> {
    let store = state.store.lock().unwrap();
    let now = chrono::Utc::now().timestamp();
    let (bucket_seconds, buckets) = store
        .time_series(range.since.as_deref(), now)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let first = range
        .since
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp())
        .or_else(|| buckets.first().map(|b| b.start))
        .unwrap_or(now);
    Ok(Json(TimeSeriesResponse {
        bucket_seconds,
        start: first.div_euclid(bucket_seconds) * bucket_seconds,
        end: now.div_euclid(bucket_seconds) * bucket_seconds,
        buckets,
    }))
}

async fn dashboard_handler(State(state): State<ServeState>) -> Response {
    match tokio::fs::read(state.dashboard_dir.join("index.html")).await {
        Ok(body) => ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], body).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "Dashboard build missing. Run `npm ci && npm run build` in dashboard/ or set OPENTRACE_DASHBOARD_DIR.").into_response(),
    }
}

async fn asset_handler(State(state): State<ServeState>, Path(file): Path<String>) -> Response {
    // Vite emits flat, content-hashed filenames in assets/. Never accept a path component.
    if file.is_empty()
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let content_type = match file.rsplit('.').next() {
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    match tokio::fs::read(state.dashboard_dir.join("assets").join(file)).await {
        Ok(body) => {
            let mut response = body.into_response();
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            response
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `GET /stream` — Server-Sent Events endpoint.
///
/// Each new `CallRecord` written to the database is broadcast to all
/// connected subscribers within ~250 ms.  Slow consumers lag-skip rather
/// than blocking the broadcaster.  A 30-second keepalive ping prevents
/// proxies and browsers from closing idle connections.
async fn stream_handler(
    State(state): State<ServeState>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let rx = state.event_tx.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|result| {
        futures_util::future::ready(match result {
            Ok(record) => serde_json::to_string(&record)
                .ok()
                .map(|json| Ok(Event::default().data(json))),
            // Subscriber lagged — skip missed records, keep stream alive.
            Err(_) => None,
        })
    });
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(std::time::Duration::from_secs(30))
            .text("ping"),
    )
}

#[derive(Deserialize)]
struct AccountQuery {
    after: Option<i64>,
}

async fn api_accounts_handler(
    State(state): State<ServeState>,
    Query(q): Query<AccountQuery>,
) -> Result<Json<Vec<serde_json::Value>>, StatusCode> {
    state
        .store
        .lock()
        .unwrap()
        .codex_usage(q.after.unwrap_or(0))
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn api_calls_handler(
    State(state): State<ServeState>,
    Query(params): Query<CallsQuery>,
) -> Json<Vec<CallRecord>> {
    let limit = params.limit.unwrap_or(100);
    let filter = QueryFilter {
        errors_only: params.errors.unwrap_or(false),
        model: params.model,
        provider: params.provider,
        agent: params.agent,
        workflow: params.workflow,
        since: params.since,
        until: params.until,
        ..Default::default()
    };
    let store = state.store.lock().unwrap();
    let mut records = store.query_filtered(limit, &filter).unwrap_or_default();
    if !params.bodies.unwrap_or(false) {
        for record in &mut records {
            record.request_body = None;
            record.response_body = None;
        }
    }
    Json(records)
}

async fn api_stats_handler(
    State(state): State<ServeState>,
    Query(range): Query<RangeQuery>,
) -> Json<StatsResponse> {
    let store = state.store.lock().unwrap();
    let stats = store.stats_since(range.since.as_deref()).unwrap_or(Stats {
        priced_calls: 0,
        total_calls: 0,
        total_input_tokens: 0,
        total_output_tokens: 0,
        cached_input_tokens: None,
        cache_reported_input_tokens: 0,
        total_cost_usd: 0.0,
        reported_cost_usd: None,
        estimated_cost_usd: None,
        avg_latency_ms: 0.0,
        error_count: 0,
        calls_last_hour: 0,
    });
    let models = store
        .stats_by_model_since(range.since.as_deref())
        .unwrap_or_default();
    let providers = store
        .stats_by_provider_since(range.since.as_deref())
        .unwrap_or_default();
    Json(StatsResponse {
        stats,
        models,
        providers,
    })
}

async fn api_search_handler(
    State(state): State<ServeState>,
    Query(params): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, (StatusCode, String)> {
    let limit = params.limit.unwrap_or(50).min(200);
    let store = state.store.lock().unwrap();
    match store.search_calls_since(&params.q, limit, params.since.as_deref()) {
        Ok(results) => {
            let count = results.len();
            Ok(Json(SearchResponse { results, count }))
        }
        Err(e) => {
            let msg = e.to_string();
            let code = if msg.contains("fts5:") || msg.contains("syntax error") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            Err((code, format!("Search error: {msg}")))
        }
    }
}

async fn api_heatmap_handler(
    State(state): State<ServeState>,
    Query(params): Query<HeatmapQuery>,
) -> Json<HeatmapResponse> {
    let days = params.days.unwrap_or(90).min(365);
    let store = state.store.lock().unwrap();
    let day_stats = store.daily_stats(days).unwrap_or_default();
    Json(HeatmapResponse { days: day_stats })
}

async fn api_detail_handler(
    State(state): State<ServeState>,
    Path(id): Path<String>,
) -> Result<Json<CallRecord>, (StatusCode, String)> {
    let store = state.store.lock().unwrap();
    match store.get_by_id(&id) {
        Ok(Some(record)) => Ok(Json(record)),
        Ok(None) => Err((
            StatusCode::NOT_FOUND,
            format!("No call found with id prefix: {id}"),
        )),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

// ---------------------------------------------------------------------------
// Workflow & agent API types
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct WorkflowResponse {
    workflow_id: String,
    calls: Vec<CallRecord>,
    total_cost_usd: f64,
    total_latency_ms: u64,
    agents: Vec<String>,
}

#[derive(Serialize)]
struct AgentsResponse {
    agents: Vec<AgentStats>,
}

async fn api_workflow_handler(
    State(state): State<ServeState>,
    Path(id): Path<String>,
) -> Result<Json<WorkflowResponse>, (StatusCode, String)> {
    let store = state.store.lock().unwrap();
    match store.query_workflow(&id) {
        Ok(calls) => {
            if calls.is_empty() {
                return Err((
                    StatusCode::NOT_FOUND,
                    format!("No calls found for workflow: {id}"),
                ));
            }
            let total_cost_usd: f64 = calls.iter().filter_map(|c| c.cost_usd).sum();
            let total_latency_ms: u64 = calls.iter().map(|c| c.latency_ms).sum();
            let mut agents: Vec<String> = calls
                .iter()
                .filter_map(|c| c.agent_name.clone())
                .collect::<std::collections::HashSet<_>>()
                .into_iter()
                .collect();
            agents.sort();
            Ok(Json(WorkflowResponse {
                workflow_id: id,
                calls,
                total_cost_usd,
                total_latency_ms,
                agents,
            }))
        }
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

async fn api_agents_handler(
    State(state): State<ServeState>,
    Query(range): Query<RangeQuery>,
) -> Json<AgentsResponse> {
    let store = state.store.lock().unwrap();
    let agents = store
        .query_agent_stats(&QueryFilter {
            since: range.since,
            ..Default::default()
        })
        .unwrap_or_default();
    Json(AgentsResponse { agents })
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub async fn cmd_serve(port: u16) -> Result<()> {
    let store = Store::open()?;
    let store = Arc::new(Mutex::new(store));

    // Capacity 256: buffers ~1s of bursts; slow subscribers lag-skip.
    let (event_tx, _) = broadcast::channel::<CallRecord>(256);

    // Background poller: detect new DB rows every 250 ms and broadcast them
    // to all /stream subscribers.  Uses query_after so each poll is cheap
    // (index scan on timestamp).  Skips DB work entirely when no one is
    // connected (receiver_count() == 0 is a single atomic load).
    {
        let store_poll = Arc::clone(&store);
        let tx = event_tx.clone();
        tokio::spawn(async move {
            // Anchor to latest existing record so only arrivals after
            // `trace serve` started are broadcast.
            let mut last_ts = {
                let s = store_poll.lock().unwrap();
                s.query_filtered(1, &crate::store::QueryFilter::default())
                    .unwrap_or_default()
                    .into_iter()
                    .next()
                    .map(|r| r.timestamp)
                    .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string())
            };
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                if tx.receiver_count() == 0 {
                    continue;
                }
                let records = {
                    let s = store_poll.lock().unwrap();
                    s.query_after(&last_ts, &crate::store::QueryFilter::default(), 50)
                        .unwrap_or_default()
                };
                for mut record in records {
                    record.request_body = None;
                    record.response_body = None;
                    last_ts = record.timestamp.clone();
                    let _ = tx.send(record); // fire-and-forget
                }
            }
        });
    }

    let dashboard_dir = std::env::var_os("OPENTRACE_DASHBOARD_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("dashboard/dist"));
    let state = ServeState {
        store,
        event_tx,
        dashboard_dir,
    };

    let app = router(state);
    let addr = format!("127.0.0.1:{}", port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;

    println!("OpenTrace dashboard  → http://localhost:{}", port);
    println!("Press Ctrl-C to stop.");

    axum::serve(listener, app).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{now_iso, Store};
    use axum::body::to_bytes;
    use tower::ServiceExt;

    fn make_record(id: &str, model: &str, status_code: u16) -> CallRecord {
        CallRecord {
            id: id.to_string(),
            timestamp: now_iso(),
            provider: "openai".to_string(),
            model: model.to_string(),
            endpoint: "/v1/chat/completions".to_string(),
            status_code,
            latency_ms: 100,
            ttft_ms: None,
            input_tokens: Some(100),
            output_tokens: Some(50),
            cost_usd: Some(0.001),
            request_body: None,
            response_body: None,
            error: None,
            provider_request_id: None,
            trace_id: None,
            parent_id: None,
            prompt_hash: None,
            tags: None,
            agent_name: None,
            workflow_id: None,
            span_name: None,
            capture: None,
        }
    }

    fn make_error_record(id: &str) -> CallRecord {
        let mut r = make_record(id, "gpt-4o", 500);
        r.error = Some("upstream error".to_string());
        r
    }

    fn test_app() -> (Router, Arc<Mutex<Store>>) {
        let store = Store::open_in_memory().unwrap();
        let store = Arc::new(Mutex::new(store));
        let (event_tx, _) = broadcast::channel::<CallRecord>(16);
        let state = ServeState {
            store: Arc::clone(&store),
            event_tx,
            dashboard_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dashboard/dist"),
        };
        (router(state), store)
    }

    #[tokio::test]
    async fn serve_api_calls_handler_returns_records() {
        let (app, store) = test_app();
        for i in 0..3u32 {
            store
                .lock()
                .unwrap()
                .insert(&make_record(&format!("id-{i}"), "gpt-4o", 200))
                .unwrap();
        }
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/calls")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let records: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        assert_eq!(records.len(), 3);
    }

    #[tokio::test]
    async fn serve_api_stats_has_expected_fields() {
        let (app, _) = test_app();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/stats")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(json["stats"]["total_calls"].is_number());
        assert!(json["models"].is_array());
    }

    #[tokio::test]
    async fn serve_errors_filter_applied() {
        let (app, store) = test_app();
        store
            .lock()
            .unwrap()
            .insert(&make_error_record("err-1"))
            .unwrap();
        store
            .lock()
            .unwrap()
            .insert(&make_record("ok-1", "gpt-4o", 200))
            .unwrap();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/calls?errors=true")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let records: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        assert_eq!(records.len(), 1);
    }

    #[tokio::test]
    async fn serve_api_search_returns_results() {
        let (app, store) = test_app();
        store
            .lock()
            .unwrap()
            .insert(&make_record("srch-1", "gpt-4o-serve-search-test", 200))
            .unwrap();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/search?q=gpt-4o-serve-search-test")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(data["count"].as_i64().unwrap() >= 1);
    }

    #[tokio::test]
    async fn serve_api_heatmap_returns_array() {
        let (app, store) = test_app();
        store
            .lock()
            .unwrap()
            .insert(&make_record("hm-1", "gpt-4o", 200))
            .unwrap();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/heatmap?days=7")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let data: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(data["days"].is_array());
    }

    #[tokio::test]
    async fn serve_playground_route_is_removed() {
        let (app, _) = test_app();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/playground")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn dashboard_reads_updated_files_without_restart() {
        use http_body_util::BodyExt;
        let dir =
            std::env::temp_dir().join(format!("opentrace-dashboard-test-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(dir.join("assets")).await.unwrap();
        // Construct a router with a private asset directory to test live file reads.
        let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let (event_tx, _) = broadcast::channel(16);
        let state = router(ServeState {
            store,
            event_tx,
            dashboard_dir: dir.clone(),
        });
        for html in ["first", "second"] {
            tokio::fs::write(dir.join("index.html"), html)
                .await
                .unwrap();
            let response = state
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri("/")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(bytes, html);
        }
        tokio::fs::write(dir.join("assets/app-123.js"), "ok")
            .await
            .unwrap();
        let response = state
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/assets/app-123.js")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        for path in ["/assets/unknown.js", "/assets/secret.txt", "/assets/%2e%2e"] {
            let response = state
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(path)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), 404);
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn missing_dashboard_build_returns_helpful_error() {
        let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let (event_tx, _) = broadcast::channel(16);
        let app = router(ServeState {
            store,
            event_tx,
            dashboard_dir: PathBuf::from("/nonexistent/opentrace-dashboard"),
        });
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn serve_api_detail_returns_record() {
        let (app, store) = test_app();
        store
            .lock()
            .unwrap()
            .insert(&make_record("detail-test-id-1234", "gpt-4o", 200))
            .unwrap();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/detail/detail-test-id-1234")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let record: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(record["model"].as_str().unwrap(), "gpt-4o");
    }

    #[tokio::test]
    async fn serve_api_detail_returns_404_for_unknown_id() {
        let (app, _) = test_app();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/detail/nonexistent-id")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 404);
    }

    #[tokio::test]
    async fn serve_stream_returns_event_stream_content_type() {
        let (app, _) = test_app();
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/stream")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let ct = resp
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            ct.contains("text/event-stream"),
            "expected SSE content-type, got: {ct}"
        );
    }

    #[tokio::test]
    async fn serve_stream_delivers_broadcast_record() {
        use http_body_util::BodyExt;

        let store = Store::open_in_memory().unwrap();
        let store = Arc::new(Mutex::new(store));
        let (event_tx, _rx) = broadcast::channel::<CallRecord>(16);
        let state = ServeState {
            store: Arc::clone(&store),
            event_tx: event_tx.clone(),
            dashboard_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dashboard/dist"),
        };
        let app = router(state);

        // Spawn a task that sends a record after a brief delay so that
        // stream_handler has time to subscribe before the send.
        let tx = event_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let _ = tx.send(make_record("sse-test-1", "gpt-4o", 200));
        });

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/stream")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(resp.status(), 200);

        // Read frames from the infinite SSE stream until we get a data line
        // or the 500ms safety timeout fires.
        let mut body = resp.into_body();
        let text = tokio::time::timeout(std::time::Duration::from_millis(500), async move {
            while let Some(Ok(frame)) = body.frame().await {
                if let Ok(data) = frame.into_data() {
                    let s = String::from_utf8_lossy(&data).into_owned();
                    if s.contains("data:") {
                        return s;
                    }
                }
            }
            String::new()
        })
        .await
        .expect("timed out waiting for SSE data frame");

        assert!(
            text.contains("data:"),
            "expected SSE data line, got: {text}"
        );
        assert!(
            text.contains("gpt-4o"),
            "expected model in SSE payload, got: {text}"
        );
    }
}
