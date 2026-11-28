// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/gateway/server.rs
// created: 2026-11-08

use std::sync::Arc;
use std::time::Duration;
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};

use crate::gateway::proxy::GatewayProxyOrchestrator;
use crate::headroom::byok_gateway::{
    read_http_request, split_uri_path_and_query, write_http_response, ParsedHttpRequest,
};

pub const DEFAULT_GATEWAY_PORT: u16 = 9099;

pub fn gateway_port() -> u16 {
    crate::util::ports::resolved_ports().ai_gateway
}

pub fn gateway_live_z(port: u16, timeout: Duration) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    use std::io::{Read, Write};
    let req = format!("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", port);
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut resp = [0u8; 256];
    let Ok(n) = stream.read(&mut resp) else {
        return false;
    };
    let s = String::from_utf8_lossy(&resp[..n]);
    s.starts_with("HTTP/1.1 200") || s.starts_with("HTTP/1.0 200")
}

pub fn is_gateway_running() -> bool {
    gateway_live_z(gateway_port(), Duration::from_millis(500))
}

pub struct GatewayServer {
    pub host: String,
    pub port: u16,
    pub orchestrator: Arc<GatewayProxyOrchestrator>,
    pub shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
}

pub struct IsolatedGatewayHandle {
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    join_handle: Option<std::thread::JoinHandle<()>>,
    pub thread_name: String,
    pub port: u16,
}

impl IsolatedGatewayHandle {
    pub fn is_finished(&self) -> bool {
        self.join_handle
            .as_ref()
            .map(|h| h.is_finished())
            .unwrap_or(true)
    }

    pub fn shutdown(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for IsolatedGatewayHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

/// Spawns Port 9099 Enterprise AI Gateway in its own isolated OS thread & Tokio reactor
/// strictly separated from Port 9100 Web Dashboard traffic so browser clients can never
/// cause TCP backpressure or reactor contention on streaming LLM inference.
pub fn spawn_isolated_gateway(
    host: &str,
    port: u16,
) -> std::io::Result<IsolatedGatewayHandle> {
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let host_owned = host.to_string();
    let thread_name = format!("toksi-gateway-{}", port);
    let tx_for_server = shutdown_tx.clone();

    let join_handle = std::thread::Builder::new()
        .name(thread_name.clone())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .thread_name("toksi-gateway-inference")
                .enable_all()
                .build()
            else {
                crate::util::logger::L.err("Failed to initialize isolated Gateway Tokio runtime");
                return;
            };
            rt.block_on(async move {
                let mut server = GatewayServer::new(&host_owned, port);
                server.shutdown_tx = Some(tx_for_server);
                if let Err(e) = server.run_with_shutdown(shutdown_rx).await {
                    crate::util::logger::L.warn(&format!("AI Gateway server error: {}", e));
                }
            });
        })?;

    Ok(IsolatedGatewayHandle {
        shutdown_tx,
        join_handle: Some(join_handle),
        thread_name,
        port,
    })
}

impl GatewayServer {
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            host: host.to_string(),
            port,
            orchestrator: Arc::new(GatewayProxyOrchestrator::new()),
            shutdown_tx: None,
        }
    }

    pub fn with_orchestrator(host: &str, port: u16, orchestrator: Arc<GatewayProxyOrchestrator>) -> Self {
        Self {
            host: host.to_string(),
            port,
            orchestrator,
            shutdown_tx: None,
        }
    }

    pub async fn run(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let shutdown_rx = self
            .shutdown_tx
            .as_ref()
            .map(|tx| tx.subscribe())
            .unwrap_or(rx);
        self.run_with_shutdown(shutdown_rx).await
    }

    pub async fn run_with_shutdown(
        &self,
        mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let addr = format!("{}:{}", self.host, self.port);
        let listener = TcpListener::bind(&addr).await?;
        crate::util::logger::L.info(&format!("AI Gateway listening on http://{}", addr));

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    break;
                }
                res = listener.accept() => {
                    match res {
                        Ok((stream, _)) => {
                            // TCP_NODELAY: disable Nagle's algorithm for sub-10us latency overhead
                            let _ = stream.set_nodelay(true);
                            let orch = self.orchestrator.clone();
                            let port = self.port;
                            tokio::spawn(async move {
                                let _ = handle_gateway_connection(stream, port, orch).await;
                            });
                        }
                        Err(e) => {
                            crate::util::logger::L.warn(&format!("Gateway accept error: {}", e));
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

async fn handle_gateway_connection(
    mut stream: TcpStream,
    port: u16,
    orchestrator: Arc<GatewayProxyOrchestrator>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    loop {
        let Some(req) = read_http_request(&mut stream).await? else {
            return Ok(());
        };

        let is_close_requested = req.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close")
        });

        let (path, _, _) = split_uri_path_and_query(&req.raw_uri);

        // Streaming SSE paths require chunked TCP streaming directly on the socket
        if ((path == "/v1/chat/completions" || path == "/v1/messages") && req.method == "POST")
            && is_stream_requested(&req.body)
        {
            let (default_provider, default_session) = if path == "/v1/messages" {
                (crate::gateway::providers::ProviderId::Anthropic, "gateway-anthropic")
            } else {
                (crate::gateway::providers::ProviderId::OpenAI, "gateway-default")
            };
            stream_gateway_request(
                &mut stream,
                &req,
                &orchestrator,
                default_provider,
                default_session,
            )
            .await?;
            if is_close_requested {
                break;
            }
            continue;
        }

        let (status, headers, response) =
            dispatch_gateway_http_parsed(port, &orchestrator, &req).await;
        let status_text = crate::headroom::byok_gateway::status_reason(status);
        write_http_response(&mut stream, status, status_text, &headers, &response).await?;

        if is_close_requested {
            break;
        }
    }
    Ok(())
}

pub async fn dispatch_gateway_http_request(
    port: u16,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
    method: &str,
    raw_uri: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let req = ParsedHttpRequest {
        method: method.to_string(),
        raw_uri: raw_uri.to_string(),
        headers: headers.to_vec(),
        body: body.to_vec(),
    };
    dispatch_gateway_http_parsed(port, orchestrator, &req).await
}

async fn dispatch_gateway_http_parsed(
    port: u16,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
    req: &ParsedHttpRequest,
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let (path, _, _) = split_uri_path_and_query(&req.raw_uri);
    let json_cors = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
    ];

    if req.method == "OPTIONS" {
        return (
            204,
            vec![
                ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
                (
                    "Access-Control-Allow-Methods".to_string(),
                    "GET, POST, OPTIONS".to_string(),
                ),
                ("Access-Control-Allow-Headers".to_string(), "*".to_string()),
            ],
            Vec::new(),
        );
    }

    if path == "/healthz" || path == "/livez" || path == "/readyz" {
        let body = json!({
            "service": "ai-gateway",
            "status": "ok",
            "port": port
        });
        return (200, json_cors, serde_json::to_vec(&body).unwrap_or_default());
    }

    if path == "/metrics" {
        let metrics_body = crate::telemetry::render_metrics();
        return (
            200,
            vec![
                (
                    "Content-Type".to_string(),
                    "text/plain; version=0.0.4; charset=utf-8".to_string(),
                ),
                ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
            ],
            metrics_body.into_bytes(),
        );
    }

    if path == "/v1/chat/completions" && req.method == "POST" {
        let (status, response) = handle_openai_chat_completions(req, orchestrator).await;
        return (status, json_cors, response);
    }

    if path == "/v1/responses" && req.method == "POST" {
        let (status, response) = handle_openai_responses(req, orchestrator).await;
        return (status, json_cors, response);
    }

    if path == "/v1/embeddings" && req.method == "POST" {
        let (status, response) = handle_openai_embeddings(req, orchestrator).await;
        return (status, json_cors, response);
    }

    if path == "/v1/models" && req.method == "GET" {
        return (200, json_cors, handle_models_list());
    }

    if path == "/v1/security/scan" && req.method == "POST" {
        let body_val: serde_json::Value =
            serde_json::from_slice(&req.body).unwrap_or(serde_json::Value::Null);
        let target = body_val.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let summary =
            crate::security::analyzer::scan_path_security(std::path::Path::new(target), None);
        let response = serde_json::to_vec(&summary).unwrap_or_else(|_| b"{}".to_vec());
        return (200, json_cors, response);
    }

    if path == "/v1/messages" && req.method == "POST" {
        let (status, response) = handle_anthropic_messages(req, orchestrator).await;
        return (status, json_cors, response);
    }

    if path.starts_with("/v1beta/models") {
        let (status, response) = handle_gemini_models(&path, req, orchestrator).await;
        return (status, json_cors, response);
    }

    let not_found = json!({
        "error": {
            "message": format!("Route not found: {} {}", req.method, path),
            "type": "invalid_request_error",
            "code": "route_not_found"
        }
    });
    (404, json_cors, serde_json::to_vec(&not_found).unwrap_or_default())
}

fn header_value<'a>(req: &'a ParsedHttpRequest, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn extract_auth_key(req: &ParsedHttpRequest) -> Option<String> {
    if let Some(auth) = header_value(req, "authorization") {
        let stripped = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
            .unwrap_or(auth)
            .trim();
        if !stripped.is_empty() {
            return Some(stripped.to_string());
        }
    }
    if let Some(k) = header_value(req, "x-api-key")
        .or_else(|| header_value(req, "x-goog-api-key"))
        .or_else(|| header_value(req, "api-key"))
    {
        let trimmed = k.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn strip_model_provider_prefix(
    model: &str,
) -> (Option<crate::gateway::providers::ProviderId>, &str) {
    use crate::gateway::providers::ProviderId;
    if let Some((prefix, rest)) = model.split_once('/')
        && let Some(pid) = ProviderId::from_name(prefix)
    {
        return (Some(pid), rest);
    }
    (None, model)
}

fn infer_provider_from_model(
    model: &str,
    default_provider: crate::gateway::providers::ProviderId,
) -> crate::gateway::providers::ProviderId {
    use crate::gateway::providers::ProviderId;
    let (explicit_prefix, bare) = strip_model_provider_prefix(model);
    if let Some(pid) = explicit_prefix {
        return pid;
    }
    let m = bare.to_lowercase();
    if m.starts_with("claude") {
        ProviderId::Anthropic
    } else if m.starts_with("gemini") {
        ProviderId::Gemini
    } else if m.starts_with("grok") {
        ProviderId::XAI
    } else if m.starts_with("deepseek") {
        ProviderId::DeepSeek
    } else if m.starts_with("mistral") || m.starts_with("codestral") {
        ProviderId::Mistral
    } else if m.starts_with("llama") || m.starts_with("qwen") || m.starts_with("ollama/") {
        ProviderId::Ollama
    } else if m.starts_with("command") {
        ProviderId::Cohere
    } else if m.starts_with("gpt") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") {
        ProviderId::OpenAI
    } else {
        default_provider
    }
}

fn common_prefix_len(a: &str, b: &str) -> usize {
    a.bytes()
        .zip(b.bytes())
        .take_while(|(x, y)| x.eq_ignore_ascii_case(y))
        .count()
}

fn gateway_error_json_bytes(
    message: &str,
    err_type: &str,
    model: &str,
    candidates: &[crate::gateway::router::RouteCandidate],
) -> Vec<u8> {
    let attempted: Vec<Value> = candidates
        .iter()
        .map(|c| {
            json!({
                "provider": c.provider.as_str(),
                "model": c.model,
                "priority": c.priority,
            })
        })
        .collect();
    let body = json!({
        "error": {
            "message": message,
            "type": err_type,
            "requested_model": model,
            "attempted_routes": attempted,
        }
    });
    serde_json::to_vec(&body).unwrap_or_default()
}

fn error_json_bytes(message: &str, err_type: &str) -> Vec<u8> {
    let body = json!({
        "error": {
            "message": message,
            "type": err_type,
        }
    });
    serde_json::to_vec(&body).unwrap_or_default()
}

fn is_stream_requested(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("stream").and_then(Value::as_bool))
        .unwrap_or(false)
}

async fn stream_gateway_request(
    stream: &mut TcpStream,
    req: &ParsedHttpRequest,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
    default_provider: crate::gateway::providers::ProviderId,
    default_session: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use tokio::io::AsyncWriteExt;
    let mut payload: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => {
            let err = error_json_bytes(&format!("Invalid JSON payload: {}", e), "invalid_request_error");
            write_http_response(
                stream,
                400,
                "Bad Request",
                &[
                    ("Content-Type".to_string(), "application/json".to_string()),
                    ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
                ],
                &err,
            ).await?;
            return Ok(());
        }
    };
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gpt-4o")
        .to_string();
    let vk = header_value(req, crate::gateway::governance::TOKSI_VK_HEADER);
    let session_id = header_value(req, "x-toksi-session").unwrap_or(default_session);
    let explicit_key = extract_auth_key(req);
    let explicit_upstream = header_value(req, "x-toksi-upstream");
    let candidates = resolve_candidates_for_request(req, &model, default_provider);
    let policy = routing_policy_for_request(req, &payload);

    let start_ts = std::time::Instant::now();
    match orchestrator
        .dispatch_stream_with_cascade_async(
            vk,
            explicit_key.as_deref(),
            explicit_upstream,
            &candidates,
            &policy,
            &mut payload,
        )
        .await
    {
        Ok((provider, mut resp, used_model)) => {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\nAccess-Control-Allow-Origin: *\r\nConnection: keep-alive\r\n\r\n";
            stream.write_all(head.as_bytes()).await?;
            stream.flush().await?;

            let mut sse_parser = crate::telemetry::SseStreamTokenParser::new();
            let mut line_buf = String::new();
            while let Some(chunk) = resp.chunk().await.ok().flatten() {
                if chunk.is_empty() {
                    continue;
                }
                let text = String::from_utf8_lossy(&chunk);
                line_buf.push_str(&text);
                while let Some(pos) = line_buf.find('\n') {
                    let line = line_buf[..pos].to_string();
                    line_buf.drain(..=pos);
                    let _ = sse_parser.feed_line(&line);
                }
                let chunk_header = format!("{:x}\r\n", chunk.len());
                stream.write_all(chunk_header.as_bytes()).await?;
                stream.write_all(&chunk).await?;
                stream.write_all(b"\r\n").await?;
                stream.flush().await?;
            }
            if !line_buf.trim().is_empty() {
                let _ = sse_parser.feed_line(&line_buf);
            }
            let usage = sse_parser.total_usage();
            if usage.prompt_tokens > 0
                || usage.completion_tokens > 0
                || usage.cached_tokens > 0
                || usage.cache_creation_tokens > 0
            {
                let _ = crate::telemetry::tokentracker::global_token_tracker().record_usage(
                    session_id,
                    "gateway",
                    provider.as_str(),
                    &used_model,
                    usage,
                    start_ts.elapsed().as_millis() as u64,
                );
            }
            stream.write_all(b"0\r\n\r\n").await?;
            stream.flush().await?;
            Ok(())
        }
        Err(e) => {
            let err = gateway_error_json_bytes(&e, "upstream_gateway_error", &model, &candidates);
            write_http_response(
                stream,
                502,
                "Bad Gateway",
                &[
                    ("Content-Type".to_string(), "application/json".to_string()),
                    ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
                ],
                &err,
            ).await
        }
    }
}

fn routing_policy_for_request(
    req: &ParsedHttpRequest,
    payload: &Value,
) -> crate::gateway::router::RoutingPolicy {
    use crate::gateway::router::{DataClass, Prefer, QualityGate, ReasoningEffort, RoutingPolicy};
    use crate::headroom::effort::{detect_effort_level, EffortLevel};
    let mapped = match detect_effort_level(&req.headers, Some(payload)) {
        EffortLevel::Low => ReasoningEffort::Low,
        EffortLevel::Medium => ReasoningEffort::Medium,
        EffortLevel::High => ReasoningEffort::High,
        EffortLevel::XHigh => ReasoningEffort::XHigh,
        EffortLevel::Max => ReasoningEffort::Max,
    };
    let data_class = match header_value(req, "x-toksi-data-class")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("confidential") | Some("private") | Some("local") => DataClass::Confidential,
        Some("internal") => DataClass::Internal,
        _ => DataClass::Public,
    };
    let prefer = match header_value(req, "x-toksi-prefer")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("latency") => Prefer::Latency,
        Some("cost") => Prefer::Cost,
        Some("quality") => Prefer::Quality,
        _ => Prefer::Balanced,
    };
    let quality_gate = header_value(req, "x-toksi-min-quality")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|min_score| QualityGate {
            min_capability_score: min_score,
            ..QualityGate::default()
        });
    RoutingPolicy {
        data_class,
        prefer,
        effort: Some(mapped),
        quality_gate,
        ..RoutingPolicy::default()
    }
}

fn build_candidate_from_profile(
    pid: crate::gateway::providers::ProviderId,
    p: &crate::db::ByokProfileRecord,
) -> crate::gateway::router::RouteCandidate {
    let mut cand = crate::gateway::router::RouteCandidate::for_provider(pid, &p.model_id);
    cand.priority = p.priority.max(0) as u32;
    let trimmed_base = p.base_url.trim();
    if !trimmed_base.is_empty() {
        cand.base_url = Some(trimmed_base.trim_end_matches('/').to_string());
    }
    cand
}

/// Resolve ordered route candidates using 4-tier matching:
/// 1) explicit provider override;
/// 2) exact / wildcard match in active DB BYOK profiles;
/// 3) longest canonical model prefix + provider-family match in active BYOK profiles;
/// 4) priority-ordered active BYOK cascade fallback, or inferred default provider.
pub fn resolve_candidates_for_model(
    explicit_provider: Option<&str>,
    model: &str,
    default_provider: crate::gateway::providers::ProviderId,
) -> Vec<crate::gateway::router::RouteCandidate> {
    use crate::gateway::providers::ProviderId;
    use crate::gateway::router::RouteCandidate;

    let (_, bare_model) = strip_model_provider_prefix(model);
    if let Some(explicit) = explicit_provider.and_then(ProviderId::from_name) {
        return vec![RouteCandidate::for_provider(explicit, bare_model)];
    }

    let mut active_profiles = Vec::new();
    if let Ok(arc) = crate::db::shared_db()
        && let Ok(db) = arc.lock()
        && let Ok(profiles) = db.list_byok_profiles()
    {
        for p in profiles {
            if p.is_active
                && let Some(pid) = ProviderId::from_name(&p.provider_id)
            {
                active_profiles.push((pid, p));
            }
        }
    }
    active_profiles.sort_by_key(|(_, p)| p.priority);

    let wildcard = model == "default" || model == "toksi-auto" || model.is_empty();
    let mut candidates = Vec::new();
    for (pid, p) in &active_profiles {
        let (_, prof_bare) = strip_model_provider_prefix(&p.model_id);
        if wildcard
            || p.model_id.eq_ignore_ascii_case(model)
            || prof_bare.eq_ignore_ascii_case(bare_model)
        {
            candidates.push(build_candidate_from_profile(*pid, p));
        }
    }

    if candidates.is_empty() && !wildcard {
        let mut prefix_matches: Vec<(usize, i64, RouteCandidate)> = Vec::new();
        let req_lower = bare_model.to_ascii_lowercase();
        for (pid, p) in &active_profiles {
            let (_, prof_bare) = strip_model_provider_prefix(&p.model_id);
            let prof_lower = prof_bare.to_ascii_lowercase();
            let shared = common_prefix_len(&req_lower, &prof_lower);
            if shared >= 4 && (req_lower.starts_with(&prof_lower) || prof_lower.starts_with(&req_lower) || shared >= 6) {
                prefix_matches.push((shared, i64::from(p.priority), build_candidate_from_profile(*pid, p)));
            }
        }
        prefix_matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, _, cand) in prefix_matches {
            candidates.push(cand);
        }
    }

    let inferred = infer_provider_from_model(model, default_provider);
    if candidates.is_empty() {
        for (pid, p) in &active_profiles {
            if *pid == inferred {
                candidates.push(build_candidate_from_profile(*pid, p));
            }
        }
    }

    if candidates.is_empty() && !active_profiles.is_empty() {
        for (pid, p) in &active_profiles {
            candidates.push(build_candidate_from_profile(*pid, p));
        }
    }

    if candidates.is_empty() {
        candidates.push(RouteCandidate::for_provider(inferred, bare_model));
    }
    candidates
}

fn resolve_candidates_for_request(
    req: &ParsedHttpRequest,
    model: &str,
    default_provider: crate::gateway::providers::ProviderId,
) -> Vec<crate::gateway::router::RouteCandidate> {
    resolve_candidates_for_model(
        header_value(req, "x-toksi-provider"),
        model,
        default_provider,
    )
}

async fn handle_openai_chat_completions(
    req: &ParsedHttpRequest,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
) -> (u16, Vec<u8>) {
    let mut payload: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => return (400, error_json_bytes(&format!("Invalid JSON payload: {}", e), "invalid_request_error")),
    };
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gpt-4o")
        .to_string();
    let vk = header_value(req, crate::gateway::governance::TOKSI_VK_HEADER);
    let session_id = header_value(req, "x-toksi-session").unwrap_or("gateway-default");
    let explicit_key = extract_auth_key(req);
    let explicit_upstream = header_value(req, "x-toksi-upstream");
    let candidates = resolve_candidates_for_request(req, &model, crate::gateway::providers::ProviderId::OpenAI);
    let policy = routing_policy_for_request(req, &payload);

    match orchestrator
        .dispatch_with_cascade_async(
            session_id,
            vk,
            explicit_key.as_deref(),
            explicit_upstream,
            &candidates,
            &policy,
            &mut payload,
        )
        .await
    {
        Ok((_, unified)) => {
            if !unified.raw.is_null() {
                (200, serde_json::to_vec(&unified.raw).unwrap_or_default())
            } else {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let resp = json!({
                    "id": unified.id,
                    "object": "chat.completion",
                    "created": now,
                    "model": unified.model,
                    "choices": [{
                        "index": 0,
                        "message": { "role": unified.role, "content": unified.content },
                        "finish_reason": unified.finish_reason.unwrap_or_else(|| "stop".to_string()),
                    }],
                    "usage": {
                        "prompt_tokens": unified.input_tokens,
                        "completion_tokens": unified.output_tokens,
                        "total_tokens": unified.input_tokens + unified.output_tokens
                    }
                });
                (200, serde_json::to_vec(&resp).unwrap_or_default())
            }
        }
        Err(e) => (
            502,
            gateway_error_json_bytes(&e, "upstream_gateway_error", &model, &candidates),
        ),
    }
}

async fn handle_openai_responses(
    req: &ParsedHttpRequest,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
) -> (u16, Vec<u8>) {
    let raw_body: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => return (400, error_json_bytes(&format!("Invalid JSON payload: {}", e), "invalid_request_error")),
    };
    let mut chat_payload = crate::gateway::compat::responses_to_chat_completions(&raw_body);
    let model = chat_payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("gpt-4o")
        .to_string();
    let vk = header_value(req, crate::gateway::governance::TOKSI_VK_HEADER);
    let session_id = header_value(req, "x-toksi-session").unwrap_or("gateway-responses");
    let explicit_key = extract_auth_key(req);
    let explicit_upstream = header_value(req, "x-toksi-upstream");
    let candidates = resolve_candidates_for_request(req, &model, crate::gateway::providers::ProviderId::OpenAI);
    let policy = routing_policy_for_request(req, &raw_body);

    match orchestrator
        .dispatch_with_cascade_async(
            session_id,
            vk,
            explicit_key.as_deref(),
            explicit_upstream,
            &candidates,
            &policy,
            &mut chat_payload,
        )
        .await
    {
        Ok((_, unified)) => {
            let source = if unified.raw.is_null() {
                json!({
                    "id": unified.id,
                    "model": unified.model,
                    "choices": [{ "message": { "content": unified.content } }],
                    "usage": { "prompt_tokens": unified.input_tokens, "completion_tokens": unified.output_tokens }
                })
            } else {
                unified.raw
            };
            let formatted = crate::gateway::compat::chat_to_responses_json(&source, &model);
            (200, serde_json::to_vec(&formatted).unwrap_or_default())
        }
        Err(e) => (
            502,
            gateway_error_json_bytes(&e, "upstream_gateway_error", &model, &candidates),
        ),
    }
}

async fn handle_openai_embeddings(
    req: &ParsedHttpRequest,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
) -> (u16, Vec<u8>) {
    use crate::gateway::providers::{ProviderCategory, ProviderId};
    let payload: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => return (400, error_json_bytes(&format!("Invalid JSON payload: {}", e), "invalid_request_error")),
    };
    let provider = header_value(req, "x-toksi-provider")
        .and_then(ProviderId::from_name)
        .unwrap_or(ProviderId::OpenAI);
    let key = extract_auth_key(req)
        .or_else(|| orchestrator.key_manager.get_available_key(provider));
    let key_str = match key {
        Some(k) => k,
        None if provider.category() == ProviderCategory::Local => String::new(),
        None => {
            return (
                502,
                error_json_bytes(
                    &format!("No API key configured for embeddings provider {}", provider.as_str()),
                    "authentication_error",
                ),
            );
        }
    };

    let endpoint = header_value(req, "x-toksi-upstream")
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!("{}/embeddings", provider.effective_endpoint().trim_end_matches('/'))
        });
    let Ok(client) = crate::gateway::reconnect::global_healing_pool().get_async_client() else {
        return (502, error_json_bytes("Failed to acquire upstream HTTP client", "upstream_gateway_error"));
    };

    let mut builder = client.post(&endpoint).json(&payload);
    if !key_str.is_empty() {
        builder = builder.bearer_auth(&key_str);
    }
    match builder.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await.unwrap_or_default();
            (status, bytes.to_vec())
        }
        Err(e) => (502, error_json_bytes(&e.to_string(), "upstream_gateway_error")),
    }
}

fn handle_models_list() -> Vec<u8> {
    let mut data: Vec<Value> = crate::gateway::providers::ProviderId::ALL
        .iter()
        .map(|p| {
            json!({
                "id": p.as_str(),
                "object": "model",
                "owned_by": format!("{:?}", p.category()).to_lowercase(),
                "endpoint": p.effective_endpoint(),
            })
        })
        .collect();
    if let Ok(arc) = crate::db::shared_db()
        && let Ok(db) = arc.lock()
        && let Ok(models) = db.list_provider_models(None)
    {
        for m in models {
            data.push(json!({
                "id": m.id,
                "object": "model",
                "owned_by": m.provider_id,
                "context_window": m.context_window,
                "max_output_tokens": m.max_output_tokens,
            }));
        }
    }
    serde_json::to_vec(&json!({ "object": "list", "data": data })).unwrap_or_default()
}

async fn handle_anthropic_messages(
    req: &ParsedHttpRequest,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
) -> (u16, Vec<u8>) {
    let mut payload: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => return (400, error_json_bytes(&format!("Invalid JSON payload: {}", e), "invalid_request_error")),
    };
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("claude-3-7-sonnet-20250219")
        .to_string();
    let vk = header_value(req, crate::gateway::governance::TOKSI_VK_HEADER);
    let session_id = header_value(req, "x-toksi-session").unwrap_or("gateway-anthropic");
    let explicit_key = extract_auth_key(req);
    let explicit_upstream = header_value(req, "x-toksi-upstream");
    let candidates = resolve_candidates_for_request(req, &model, crate::gateway::providers::ProviderId::Anthropic);
    let policy = routing_policy_for_request(req, &payload);

    match orchestrator
        .dispatch_with_cascade_async(
            session_id,
            vk,
            explicit_key.as_deref(),
            explicit_upstream,
            &candidates,
            &policy,
            &mut payload,
        )
        .await
    {
        Ok((_, unified)) => {
            if !unified.raw.is_null() {
                (200, serde_json::to_vec(&unified.raw).unwrap_or_default())
            } else {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let resp = json!({
                    "id": if unified.id.is_empty() { format!("msg_{}", now) } else { unified.id },
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "text", "text": unified.content }],
                    "model": unified.model,
                    "stop_reason": unified.finish_reason.unwrap_or_else(|| "end_turn".to_string()),
                    "usage": {
                        "input_tokens": unified.input_tokens,
                        "output_tokens": unified.output_tokens
                    }
                });
                (200, serde_json::to_vec(&resp).unwrap_or_default())
            }
        }
        Err(e) => (
            502,
            gateway_error_json_bytes(&e, "upstream_gateway_error", &model, &candidates),
        ),
    }
}

async fn handle_gemini_models(
    path: &str,
    req: &ParsedHttpRequest,
    orchestrator: &Arc<GatewayProxyOrchestrator>,
) -> (u16, Vec<u8>) {
    if req.method == "GET" {
        let resp = json!({
            "models": [
                {
                    "name": "models/gemini-2.5-pro",
                    "displayName": "Gemini 2.5 Pro",
                    "supportedGenerationMethods": ["generateContent", "countTokens"]
                },
                {
                    "name": "models/gemini-2.5-flash",
                    "displayName": "Gemini 2.5 Flash",
                    "supportedGenerationMethods": ["generateContent", "countTokens"]
                }
            ]
        });
        return (200, serde_json::to_vec(&resp).unwrap_or_default());
    }

    let raw_body: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => return (400, error_json_bytes(&format!("Invalid JSON payload: {}", e), "invalid_request_error")),
    };
    let model = path
        .trim_start_matches("/v1beta/models/")
        .split(':')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("gemini-2.5-flash")
        .to_string();

    // Normalize Gemini `contents` to `messages` so Headroom & cascade can run uniformly
    let messages: Vec<Value> = raw_body
        .get("contents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| {
                    let role = c.get("role").and_then(Value::as_str).unwrap_or("user");
                    let text = c
                        .get("parts")
                        .and_then(Value::as_array)
                        .and_then(|p| p.first())
                        .and_then(|p| p.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    json!({ "role": if role == "model" { "assistant" } else { role }, "content": text })
                })
                .collect()
        })
        .unwrap_or_default();

    let mut chat_payload = json!({ "model": model, "messages": messages });
    let vk = header_value(req, crate::gateway::governance::TOKSI_VK_HEADER);
    let session_id = header_value(req, "x-toksi-session").unwrap_or("gateway-gemini");
    let explicit_key = extract_auth_key(req);
    let explicit_upstream = header_value(req, "x-toksi-upstream");
    let candidates = resolve_candidates_for_request(req, &model, crate::gateway::providers::ProviderId::Gemini);
    let policy = routing_policy_for_request(req, &raw_body);

    match orchestrator
        .dispatch_with_cascade_async(
            session_id,
            vk,
            explicit_key.as_deref(),
            explicit_upstream,
            &candidates,
            &policy,
            &mut chat_payload,
        )
        .await
    {
        Ok((_, unified)) => {
            if !unified.raw.is_null() && unified.raw.get("candidates").is_some() {
                (200, serde_json::to_vec(&unified.raw).unwrap_or_default())
            } else {
                let resp = json!({
                    "candidates": [{
                        "content": {
                            "parts": [{ "text": unified.content }],
                            "role": "model"
                        },
                        "finishReason": "STOP"
                    }],
                    "usageMetadata": {
                        "promptTokenCount": unified.input_tokens,
                        "candidatesTokenCount": unified.output_tokens,
                        "totalTokenCount": unified.input_tokens + unified.output_tokens
                    }
                });
                (200, serde_json::to_vec(&resp).unwrap_or_default())
            }
        }
        Err(e) => (
            502,
            gateway_error_json_bytes(&e, "upstream_gateway_error", &model, &candidates),
        ),
    }
}
