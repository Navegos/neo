// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/headroom/proxy.rs
// created: 2026-10-05
// lastModified: 2026-11-16

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};
use crate::gateway::GatewayProxyOrchestrator;

static GATEWAY_ORCHESTRATOR: OnceLock<Arc<GatewayProxyOrchestrator>> = OnceLock::new();

pub fn gateway_orchestrator() -> &'static Arc<GatewayProxyOrchestrator> {
    GATEWAY_ORCHESTRATOR.get_or_init(|| Arc::new(GatewayProxyOrchestrator::new()))
}
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::Ipv6Addr;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};
use serde::{Deserialize, Serialize};

use super::autostart::disable_proxy_autostart;
use super::byok_gateway::{
    byok_gateway_live, byok_routes_configured, byok_routes_path, start_byok_gateway,
    stop_byok_gateway,
};
pub use super::copilot_daemon::ensure_copilot_proxy_up;
use super::process_identity::{
    identify_process, kill_process, process_gone, process_identity_supported, spawn_detached,
    ProcessIdentityInfo,
};
pub use super::watchdog::run_proxy_watchdog;
use super::watchdog::{
    clear_proxy_stop_request, proxy_stop_requested, request_proxy_stop, run_headroom_supervised,
};
use crate::util::byok::{byok_gateway_port, parse_byok_routes};
use crate::util::headroom::headroom_paths_resolved;
use crate::util::headroom_proxy::{
    clear_headroom_proxy_runtime, headroom_proxy_openai_url, headroom_proxy_port,
    headroom_proxy_url, proxy_routing_enabled, read_proxy_runtime, save_headroom_proxy_runtime,
    set_proxy_routing_enabled, ProxyRuntime,
};
use crate::util::logger::{with_quiet, L};
use crate::util::paths::{
    ensure_dir, exists, read_file_safe, toksi_data_dir, which, write_file_atomic, IS_WIN,
};

pub const PROXY_READY_TIMEOUT: Duration = Duration::from_secs(15);
pub const PROXY_STOP_TIMEOUT: Duration = Duration::from_secs(5);
pub const PROXY_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
pub const PROXY_POLL_INTERVAL: Duration = Duration::from_millis(300);
#[cfg(windows)]
pub const PROXY_IDENTITY_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(not(windows))]
pub const PROXY_IDENTITY_TIMEOUT: Duration = Duration::from_secs(2);
pub const PROXY_START_LOCK_WAIT: Duration = Duration::from_secs(30);
pub const PROXY_START_LOCK_STALE: Duration = Duration::from_secs(60);
pub const DEFAULT_ANTHROPIC_TARGET_URL: &str = "https://api.anthropic.com";
pub const DEFAULT_OPENAI_TARGET_URL: &str = "https://api.openai.com";
pub const HEADROOM_UPSTREAM_RESOLVE_TIMEOUT: &str = "8";

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ProxyOwnership {
    pub pid: u32,
    pub executable: String,
    pub args: Vec<String>,
    pub start_fingerprint: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub allowed_base_urls: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ProxySupervisedState {
    pub pid: u32,
    pub executable: String,
    pub args: Vec<String>,
    #[serde(rename = "start_fingerprint")]
    pub start: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub allowed_base_urls: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub manager_args: Vec<String>,
}

pub fn proxy_port() -> u16 {
    headroom_proxy_port()
}

/// Extracts the latest user prompt text from OpenAI/Anthropic/Gemini chat payloads
/// and intercepts any of the 16 Toksi slash commands in `< 5ms` without upstream round-trips.
pub fn try_intercept_chat_slash(path: &str, json_val: &serde_json::Value) -> Option<(String, String)> {
    let user_text = extract_last_user_text(json_val)?;
    let trimmed = user_text.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let res = crate::agent_runtime::global_slash_engine().execute(trimmed, "proxy-hooked-agent");
    if !res.handled {
        return None;
    }

    let is_stream = json_val
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || path.contains("stream");

    if path.contains("/v1/messages") {
        if is_stream {
            let delta = serde_json::json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "text_delta", "text": res.output }
            });
            let sse = format!(
                "event: content_block_delta\ndata: {}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                delta
            );
            return Some(("text/event-stream".to_string(), sse));
        }
        let body = serde_json::json!({
            "id": "msg_toksi_slash",
            "type": "message",
            "role": "assistant",
            "content": [{ "type": "text", "text": res.output }],
            "stop_reason": "end_turn"
        });
        return Some(("application/json".to_string(), body.to_string()));
    }

    if path.contains("Content") || path.contains("gemini") {
        let body = serde_json::json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": res.output }] },
                "finishReason": "STOP"
            }]
        });
        return Some(("application/json".to_string(), body.to_string()));
    }

    if is_stream {
        let chunk = serde_json::json!({
            "id": "chatcmpl-toksi-slash",
            "object": "chat.completion.chunk",
            "choices": [{ "index": 0, "delta": { "role": "assistant", "content": res.output }, "finish_reason": "stop" }]
        });
        let sse = format!("data: {}\n\ndata: [DONE]\n\n", chunk);
        return Some(("text/event-stream".to_string(), sse));
    }

    let body = serde_json::json!({
        "id": "chatcmpl-toksi-slash",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": res.output },
            "finish_reason": "stop"
        }]
    });
    Some(("application/json".to_string(), body.to_string()))
}

fn extract_last_user_text(json_val: &serde_json::Value) -> Option<String> {
    if let Some(msgs) = json_val.get("messages").and_then(|v| v.as_array()) {
        for m in msgs.iter().rev() {
            let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("");
            if role == "user" {
                if let Some(s) = m.get("content").and_then(|v| v.as_str()) {
                    return Some(s.to_string());
                }
                if let Some(parts) = m.get("content").and_then(|v| v.as_array()) {
                    for p in parts {
                        if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                            return Some(t.to_string());
                        }
                    }
                }
            }
        }
    }
    if let Some(contents) = json_val.get("contents").and_then(|v| v.as_array()) {
        for c in contents.iter().rev() {
            if let Some(parts) = c.get("parts").and_then(|v| v.as_array()) {
                for p in parts {
                    if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                        return Some(t.to_string());
                    }
                }
            }
        }
    }
    json_val
        .get("input")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
}

pub fn proxy_url() -> String {
    headroom_proxy_url()
}

pub fn proxy_openai_url() -> String {
    headroom_proxy_openai_url()
}

pub fn proxy_ownership_file() -> String {
    proxy_files().0
}

/// Returns the provider hosts Headroom should reach.
pub fn real_upstream_urls() -> (String, String) {
    let mut anthropic = DEFAULT_ANTHROPIC_TARGET_URL.to_string();
    let mut openai = DEFAULT_OPENAI_TARGET_URL.to_string();

    if let Some(v) = crate::config::resolve_custom_base_url("anthropic") {
        anthropic = v;
    } else if let Ok(v) = std::env::var("TOKSI_HEADROOM_ANTHROPIC_URL")
        && !v.trim().is_empty()
    {
        anthropic = v.trim().to_string();
    } else if let Some(st) = read_proxy_runtime()
        && !st.anthropic_api_url.is_empty()
    {
        anthropic = st.anthropic_api_url;
    }

    if let Some(v) = crate::config::resolve_custom_base_url("openai") {
        openai = v;
    } else if let Ok(v) = std::env::var("TOKSI_HEADROOM_OPENAI_URL")
        && !v.trim().is_empty()
    {
        openai = v.trim().to_string();
    } else if let Some(st) = read_proxy_runtime()
        && !st.openai_api_url.is_empty()
    {
        openai = st.openai_api_url;
    }

    (anthropic, openai)
}

/// Returns the URLs passed to `headroom proxy --*-api-url`.
pub fn proxy_upstream_urls() -> (String, String) {
    real_upstream_urls()
}

/// Returns optional upstream overrides for the Gemini (`--gemini-api-url`)
/// and CloudCode (`--cloudcode-api-url`) provider routes.
pub fn proxy_upstream_gemini_urls() -> (String, String) {
    let gemini = if let Some(v) = crate::config::resolve_custom_base_url("gemini") {
        v
    } else if let Ok(v) = std::env::var("TOKSI_HEADROOM_GEMINI_URL") {
        v.trim().to_string()
    } else if let Some(st) = read_proxy_runtime() {
        st.gemini_api_url
    } else {
        String::new()
    };

    let cloudcode = if let Some(v) = crate::config::resolve_custom_base_url("cloudcode") {
        v
    } else if let Ok(v) = std::env::var("TOKSI_HEADROOM_CLOUDCODE_URL") {
        v.trim().to_string()
    } else if let Some(st) = read_proxy_runtime() {
        st.cloudcode_api_url
    } else {
        String::new()
    };

    (gemini, cloudcode)
}

pub fn proxy_upstream_aicode_url() -> String {
    if let Ok(v) = std::env::var("TOKSI_HEADROOM_AICODE_URL").or_else(|_| std::env::var("AICODE_ENDPOINT_URL")) {
        let trimmed = v.trim().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    "https://aicode.googleapis.com".to_string()
}

pub fn proxy_args(port: u16) -> Vec<String> {
    let (anthropic, openai) = proxy_upstream_urls();
    let (gemini, cloudcode) = proxy_upstream_gemini_urls();
    proxy_args_for_urls(port, &anthropic, &openai, &gemini, &cloudcode)
}

pub fn proxy_args_for_urls(
    port: u16,
    anthropic: &str,
    openai: &str,
    gemini: &str,
    cloudcode: &str,
) -> Vec<String> {
    let mut args = vec![
        "__proxy-run".to_string(),
        "--port".to_string(),
        port.to_string(),
        "--no-cache".to_string(),
        "--anthropic-api-url".to_string(),
        anthropic.to_string(),
        "--openai-api-url".to_string(),
        openai.to_string(),
    ];
    if !gemini.is_empty() {
        args.push("--gemini-api-url".to_string());
        args.push(gemini.to_string());
    }
    if !cloudcode.is_empty() {
        args.push("--cloudcode-api-url".to_string());
        args.push(cloudcode.to_string());
    }
    args
}

pub fn proxy_args_from_runtime(port: u16) -> Vec<String> {
    if let Some(st) = read_proxy_runtime()
        && !st.anthropic_api_url.trim().is_empty() && !st.openai_api_url.trim().is_empty() {
            return proxy_args_for_urls(
                port,
                &st.anthropic_api_url,
                &st.openai_api_url,
                &st.gemini_api_url,
                &st.cloudcode_api_url,
            );
        }
    proxy_args(port)
}

pub fn proxy_port_from_runtime() -> u16 {
    if let Some(st) = read_proxy_runtime()
        && st.port > 0 {
            return st.port;
        }
    proxy_port()
}

pub fn proxy_daemon_env() -> Vec<(String, String)> {
    const BLOCKED: &[&str] = &[
        "TOKSI_PROXY_PROVIDER",
        "TOKSI_HEADROOM_PROXY_PORT",
        "TOKSI_HEADROOM_ANTHROPIC_URL",
        "TOKSI_HEADROOM_OPENAI_URL",
        "TOKSI_HEADROOM_GEMINI_URL",
        "TOKSI_HEADROOM_CLOUDCODE_URL",
        "OPENAI_TARGET_API_URL",
        "ANTHROPIC_TARGET_API_URL",
        "GROK_MODELS_BASE_URL",
        "HEADROOM_UPSTREAM_RESOLVE_TIMEOUT_S",
        "HEADROOM_ALLOWED_BASE_URLS",
    ];

    let mut out: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| !BLOCKED.contains(&k.as_str()))
        .collect();

    let timeout = std::env::var("HEADROOM_UPSTREAM_RESOLVE_TIMEOUT_S")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| HEADROOM_UPSTREAM_RESOLVE_TIMEOUT.to_string());
    out.push(("HEADROOM_UPSTREAM_RESOLVE_TIMEOUT_S".to_string(), timeout));

    let allowed = headroom_allowed_base_urls();
    if !allowed.is_empty() {
        out.push(("HEADROOM_ALLOWED_BASE_URLS".to_string(), allowed));
    }
    out
}

pub fn canonical_allowlist_origin(
    raw: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("empty origin".into());
    }
    let Some((scheme_raw, after_scheme)) = raw.split_once("://") else {
        return Err(format!("origin missing scheme: {}", raw).into());
    };
    let scheme = scheme_raw.to_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
        return Err(format!("unsupported scheme: {}", scheme).into());
    }
    if after_scheme.contains('#') {
        return Err(format!("origin must not contain fragment: {}", raw).into());
    }
    if after_scheme.contains('?') {
        return Err(format!("origin must not contain query string: {}", raw).into());
    }
    let (authority, path) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, ""),
    };
    if !path.is_empty() && path != "/" {
        return Err(format!("origin must not contain path: {}", raw).into());
    }
    if authority.contains('@') {
        return Err(format!("origin must not contain userinfo: {}", raw).into());
    }
    if authority.ends_with(':') {
        return Err(format!("origin has empty port: {}", raw).into());
    }

    let (hostname, port_str) = if authority.starts_with('[') || authority.contains(']') {
        if !authority.starts_with('[') || !authority.contains(']') {
            return Err(format!("malformed IPv6 literal in origin: {}", raw).into());
        }
        let Some(close) = authority.find(']') else {
            return Err(format!("malformed IPv6 literal in origin: {}", raw).into());
        };
        let host_inner = &authority[1..close];
        let rest = &authority[close + 1..];
        if host_inner.is_empty() {
            return Err(format!("missing host in origin: {}", raw).into());
        }
        if host_inner.contains('%') {
            return Err(format!("IPv6 zone identifiers not allowed: {}", raw).into());
        }
        if host_inner.chars().any(|c| matches!(c, ' ' | '\t' | '\r' | '\n')) {
            return Err(format!("host contains whitespace: {}", raw).into());
        }
        if host_inner.parse::<Ipv6Addr>().is_err() {
            return Err(format!("invalid IPv6 address: {}", raw).into());
        }
        let port = if rest.is_empty() {
            ""
        } else if let Some(p) = rest.strip_prefix(':') {
            p
        } else {
            return Err(format!("malformed IPv6 literal in origin: {}", raw).into());
        };
        (host_inner.to_lowercase(), port)
    } else {
        if authority.matches(':').count() > 1 {
            return Err(format!("invalid colon in hostname: {}", raw).into());
        }
        let (h, p) = match authority.split_once(':') {
            Some((h, p)) => (h, p),
            None => (authority, ""),
        };
        if h.is_empty() {
            return Err(format!("missing host in origin: {}", raw).into());
        }
        if h.contains('%') {
            return Err(format!("IPv6 zone identifiers not allowed: {}", raw).into());
        }
        if h.chars().any(|c| matches!(c, ' ' | '\t' | '\r' | '\n')) {
            return Err(format!("host contains whitespace: {}", raw).into());
        }
        (h.to_lowercase(), p)
    };

    if !port_str.is_empty() {
        let p: i32 = port_str
            .parse()
            .map_err(|_| format!("invalid port in origin: {}", raw))?;
        if p <= 0 || p > 65535 {
            return Err(format!("invalid port in origin: {}", raw).into());
        }
    }

    let is_default_port = port_str.is_empty()
        || ((scheme == "http" || scheme == "ws") && port_str == "80")
        || ((scheme == "https" || scheme == "wss") && port_str == "443");

    if is_default_port {
        if hostname.contains(':') {
            Ok(format!("{}://[{}]", scheme, hostname))
        } else {
            Ok(format!("{}://{}", scheme, hostname))
        }
    } else if hostname.contains(':') {
        Ok(format!("{}://[{}]:{}", scheme, hostname, port_str))
    } else {
        Ok(format!("{}://{}:{}", scheme, hostname, port_str))
    }
}

pub fn headroom_allowed_base_urls() -> String {
    headroom_allowed_base_urls_checked().unwrap_or_default()
}

pub fn headroom_allowed_base_urls_checked() -> Result<String, Box<dyn std::error::Error + Send + Sync>>
{
    let mut allowed = BTreeSet::new();
    if let Ok(existing) = std::env::var("HEADROOM_ALLOWED_BASE_URLS") {
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            for part in trimmed.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                let canon = canonical_allowlist_origin(p).map_err(
                    |e| -> Box<dyn std::error::Error + Send + Sync> {
                        format!("invalid HEADROOM_ALLOWED_BASE_URLS entry {:?}: {}", p, e).into()
                    },
                )?;
                allowed.insert(canon);
            }
        }
    }

    let port_str = byok_gateway_port().to_string();
    for origin in [
        format!("http://127.0.0.1:{}", port_str),
        format!("http://localhost:{}", port_str),
    ] {
        if let Ok(canon) = canonical_allowlist_origin(&origin) {
            allowed.insert(canon);
        }
    }

    let routes_file = byok_routes_path();
    let routes = if let Some(raw) = read_file_safe(&routes_file) {
        match parse_byok_routes(&raw) {
            Ok(r) => r,
            Err(err) => {
                L.warn(&format!("reading BYOK routes for allowlist: {}", err));
                if exists(&routes_file) {
                    return Err(
                        format!("failed to parse configured BYOK route registry: {}", err).into(),
                    );
                }
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    for r in routes {
        if !r.upstream.is_empty() {
            if let Ok(u) = url::Url::parse(&r.upstream) {
                if let Some(host) = u.host_str() {
                    let origin_raw = match u.port() {
                        Some(p) => format!("{}://{}:{}", u.scheme(), host, p),
                        None => format!("{}://{}", u.scheme(), host),
                    };
                    if let Ok(canon) = canonical_allowlist_origin(&origin_raw) {
                        allowed.insert(canon);
                    } else {
                        L.warn(&format!("ignoring invalid BYOK upstream origin: {}", r.upstream));
                    }
                } else {
                    L.warn(&format!("ignoring unparseable BYOK upstream: {}", r.upstream));
                }
            } else {
                L.warn(&format!("ignoring unparseable BYOK upstream: {}", r.upstream));
            }
        }
    }

    let keys: Vec<String> = allowed.into_iter().collect();
    Ok(keys.join(","))
}

/// Validates an optional `x-headroom-base-url` override header without blocking the Tokio reactor.
/// Rejects private, loopback, link-local, or non-HTTP(S) targets unless explicitly allowlisted
/// in `HEADROOM_ALLOWED_BASE_URLS` / configured BYOK origins.
pub fn validate_headroom_base_url_override(
    headers: &[(String, String)],
) -> Result<Option<String>, String> {
    let Some((_, raw)) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-headroom-base-url"))
    else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|e| format!("Invalid x-headroom-base-url '{}': {}", trimmed, e))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Unsupported scheme '{}' in x-headroom-base-url",
            parsed.scheme()
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Missing host in x-headroom-base-url".to_string())?;
    let origin_raw = match parsed.port() {
        Some(p) => format!("{}://{}:{}", parsed.scheme(), host, p),
        None => format!("{}://{}", parsed.scheme(), host),
    };
    let canon = canonical_allowlist_origin(&origin_raw)
        .map_err(|e| format!("Invalid origin in x-headroom-base-url: {}", e))?;

    let allowed = headroom_allowed_base_urls();
    if allowed.split(',').any(|entry| !entry.is_empty() && entry == canon) {
        return Ok(Some(trimmed.trim_end_matches('/').to_string()));
    }

    let clean_host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if clean_host == "localhost"
        || clean_host.ends_with(".localhost")
        || clean_host.ends_with(".local")
        || clean_host == "metadata.google.internal"
    {
        return Err(format!(
            "Rejected private or non-allowlisted x-headroom-base-url host: {}",
            clean_host
        ));
    }

    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        if !super::byok_gateway::is_public_upstream_ip(ip) {
            return Err(format!(
                "Rejected private IP in x-headroom-base-url: {}",
                ip
            ));
        }
        return Ok(Some(trimmed.trim_end_matches('/').to_string()));
    }

    use std::net::ToSocketAddrs;
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs: Vec<std::net::SocketAddr> = (clean_host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for x-headroom-base-url '{}': {}", clean_host, e))?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !super::byok_gateway::is_public_upstream_ip(a.ip())) {
        return Err(format!(
            "Rejected x-headroom-base-url '{}' resolving to private/non-public address",
            clean_host
        ));
    }

    Ok(Some(trimmed.trim_end_matches('/').to_string()))
}

pub async fn validate_headroom_base_url_override_async(
    headers: Vec<(String, String)>,
) -> Result<Option<String>, String> {
    tokio::task::spawn_blocking(move || validate_headroom_base_url_override(&headers))
        .await
        .map_err(|e| format!("x-headroom-base-url validation task error: {}", e))?
}

pub fn resolve_headroom_bin() -> String {
    let t = crate::util::paths::toksi_persisted_abs();
    if !t.is_empty() && exists(&t) {
        return t;
    }
    let t_abs = crate::util::paths::toksi_abs();
    if !t_abs.is_empty() && exists(&t_abs) {
        return t_abs;
    }
    if let Ok(cur) = std::env::current_exe() {
        let s = cur.to_string_lossy().to_string();
        if exists(&s) && !crate::util::paths::is_test_executable(&s) {
            return s;
        }
    }
    let w_toksi = which("toksi");
    if !w_toksi.is_empty() && exists(&w_toksi) {
        return w_toksi;
    }
    String::new()
}

pub fn proxy_live_z(port: u16) -> bool {
    proxy_live_z_for_port_timeout(port, PROXY_PROBE_TIMEOUT)
}

pub fn proxy_live_z_timeout(timeout: Duration) -> bool {
    proxy_live_z_for_port_timeout(proxy_port(), timeout)
}

fn proxy_live_z_for_port_timeout(port: u16, timeout: Duration) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    use std::io::Read;
    let req = format!(
        "GET /livez HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        port
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 512];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    if n == 0 {
        return false;
    }
    let s = String::from_utf8_lossy(&buf[..n]);
    (s.starts_with("HTTP/1.1 200") || s.starts_with("HTTP/1.0 200"))
        && (s.contains("headroom-proxy")
            || s.contains("toksi-headroom-native")
            || s.contains("\"status\":\"ok\""))
}

pub fn proxy_running() -> bool {
    proxy_live_z(proxy_port())
}

/// Starts the daemon when it is not already running.
/// Quiet so hook/MCP stdout (JSON protocols) stays clean.
pub fn ensure_proxy_up() {
    let _ = ensure_proxy_up_checked();
}

pub fn ensure_proxy_up_checked() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if !proxy_routing_enabled() {
        return Ok(());
    }
    with_quiet(start_proxy)
}

pub fn run_proxy_foreground() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let port = proxy_port_from_runtime();
    if read_proxy_runtime().is_none() {
        persist_proxy_runtime(port)
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy runtime record: {}", e).into() })?;
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(run_native_headroom_proxy(port))
}

pub async fn run_native_headroom_proxy(port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use tokio::net::TcpListener;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(addr).await?;
    L.info(&format!("headroom native proxy listening on http://127.0.0.1:{}", port));

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(async move {
                    let _ = serve_headroom_connection(stream).await;
                });
            }
            Err(_) => break,
        }
    }
    Ok(())
}

enum PreparedHeadroomRoute {
    Immediate((u16, Vec<(String, String)>, Vec<u8>)),
    Forward {
        target_base: String,
        path: String,
        query: String,
    },
}

/// Classify consolidated Copilot traffic routed through central Headroom `:8787`.
/// Returns `Some((is_cli, rewritten_path))` when matching `/copilot/vscode/*`, `/copilot/cli/*`,
/// or `X-Toksi-Agent: copilot*`.
pub fn classify_consolidated_copilot_route(
    path: &str,
    headers: &[(String, String)],
) -> Option<(bool, String)> {
    if let Some(rest) = path.strip_prefix("/copilot/cli") {
        let rewritten = if rest.is_empty() { "/chat/completions".to_string() } else { rest.to_string() };
        return Some((true, rewritten));
    }
    if let Some(rest) = path.strip_prefix("/copilot/vscode") {
        let rewritten = if rest.is_empty() { "/chat/completions".to_string() } else { rest.to_string() };
        return Some((false, rewritten));
    }
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("x-toksi-agent") {
            let lower = v.trim().to_ascii_lowercase();
            if lower == "copilot-cli" {
                return Some((true, path.to_string()));
            }
            if lower == "copilot" || lower == "copilot-vscode" {
                return Some((false, path.to_string()));
            }
        }
    }
    None
}

async fn prepare_headroom_proxy_route(
    req: &mut super::byok_gateway::ParsedHttpRequest,
) -> PreparedHeadroomRoute {
    let (path, _, query) = super::byok_gateway::split_uri_path_and_query(&req.raw_uri);

    if path == "/livez" || path == "/healthz" || path == "/readyz" {
        return PreparedHeadroomRoute::Immediate((
            200,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            br#"{"service":"headroom-proxy","status":"ok"}"#.to_vec(),
        ));
    }

    if path == "/metrics" {
        let metrics_body = crate::telemetry::render_metrics();
        return PreparedHeadroomRoute::Immediate((
            200,
            vec![
                (
                    "Content-Type".to_string(),
                    "text/plain; version=0.0.4; charset=utf-8".to_string(),
                ),
                ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
            ],
            metrics_body.into_bytes(),
        ));
    }

    if req.method.eq_ignore_ascii_case("OPTIONS") {
        let headers = vec![
            ("Access-Control-Allow-Origin".to_string(), "*".to_string()),
            (
                "Access-Control-Allow-Methods".to_string(),
                "GET, POST, PUT, DELETE, OPTIONS".to_string(),
            ),
            ("Access-Control-Allow-Headers".to_string(), "*".to_string()),
            ("Access-Control-Max-Age".to_string(), "86400".to_string()),
        ];
        return PreparedHeadroomRoute::Immediate((204, headers, Vec::new()));
    }

    let override_base_url =
        match validate_headroom_base_url_override_async(req.headers.clone()).await {
            Ok(url_opt) => url_opt,
            Err(err_msg) => {
                let err_json = serde_json::json!({
                    "error": {
                        "type": "invalid_request_error",
                        "message": err_msg
                    }
                });
                return PreparedHeadroomRoute::Immediate((
                    400,
                    vec![("Content-Type".to_string(), "application/json".to_string())],
                    serde_json::to_vec(&err_json).unwrap_or_default(),
                ));
            }
        };

    let is_connect_proto = super::byok_gateway::is_proto_or_connect_request(&path, &req.headers);

    if !is_connect_proto && req.method.eq_ignore_ascii_case("POST") && !req.body.is_empty() {
        let is_llm_path = path.starts_with("/v1/messages")
            || path.starts_with("/byok/")
            || path.contains(":generateContent")
            || path.contains(":streamGenerateContent")
            || path.contains(":generateCode")
            || path.contains(":streamGenerateCode")
            || path.contains(":generateMessage")
            || path.contains(":streamGenerateMessage")
            || path.ends_with("/chat/completions")
            || path.ends_with("/completions")
            || path.ends_with("/responses")
            || path.ends_with("/converse");

        if is_llm_path
            && let Ok(json_val) = serde_json::from_slice::<serde_json::Value>(&req.body)
        {
            if let Some((ctype, payload)) = try_intercept_chat_slash(&path, &json_val) {
                return PreparedHeadroomRoute::Immediate((
                    200,
                    vec![
                        ("Content-Type".to_string(), ctype),
                        ("X-Toksi-Slash".to_string(), "HIT".to_string()),
                    ],
                    payload.into_bytes(),
                ));
            }
            let has_prompt_body = json_val.get("messages").is_some()
                || json_val.get("contents").is_some()
                || json_val.get("input").is_some();
            if has_prompt_body {
                let prov_label = if path.contains("messages") {
                    "anthropic"
                } else if path.contains("gemini") || path.contains("Content") {
                    "gemini"
                } else {
                    "openai"
                };
                let prompt_str = json_val.to_string();
                if let Some(cached) = crate::gateway::semantic_cache::global_semantic_cache()
                    .lookup_or_semantic(prov_label, &prompt_str)
                {
                    let ctype = if path.contains("stream") {
                        "text/event-stream".to_string()
                    } else {
                        "application/json".to_string()
                    };
                    let payload = if path.contains("stream") {
                        format!("data: {}\n\ndata: [DONE]\n\n", cached)
                    } else {
                        cached
                    };
                    return PreparedHeadroomRoute::Immediate((
                        200,
                        vec![
                            ("Content-Type".to_string(), ctype),
                            ("X-Toksi-Cache".to_string(), "HIT".to_string()),
                        ],
                        payload.into_bytes(),
                    ));
                }
                let (compressed, stats) = super::effort::HeadroomEffortCompressor::default()
                    .compress_http_request(&path, &req.headers, &req.body);
                if compressed.len() < req.body.len() || stats.mcp_tools_pruned > 0 {
                    crate::telemetry::collector::try_send_telemetry_event(
                        crate::telemetry::collector::TelemetryEvent::HeadroomOptimization {
                            raw_bytes: stats.original_bytes,
                            compressed_bytes: stats.compressed_bytes,
                            pruned_tools: stats.mcp_tools_pruned,
                        },
                    );
                }
                if compressed.len() < req.body.len() {
                    crate::util::logger::L.debug(&format!(
                        "[HEADROOM] effort={} compressed {} bytes -> {} bytes",
                        stats.effort.as_str(),
                        req.body.len(),
                        compressed.len(),
                    ));
                    req.body = compressed;
                }
            }
        }
    }

    let has_byok_header = req
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case(super::byok_gateway::BYOK_ROUTE_HEADER));
    if has_byok_header || path.starts_with("/byok/") {
        let resp = super::byok_gateway::handle_byok_gateway_request(
            &req.method,
            &req.raw_uri,
            &req.headers,
            &req.body,
            None,
        )
        .await;
        return PreparedHeadroomRoute::Immediate(resp);
    }

    if override_base_url.is_none()
        && let Some((is_cli, rewritten_path)) = classify_consolidated_copilot_route(&path, &req.headers)
    {
        let ports = crate::config::resolved_ports();
        let target_port = if is_cli {
            ports.copilot_cli_proxy
        } else {
            ports.copilot_vscode_proxy
        };
        let service_name = if is_cli { "copilot-cli" } else { "copilot-vscode" };
        let rewritten_uri = if query.is_empty() {
            rewritten_path
        } else {
            format!("{rewritten_path}?{query}")
        };
        let (status, mut hdrs, resp_body) = super::copilot_daemon::dispatch_copilot_proxy_http_request(
            target_port,
            service_name,
            is_cli,
            &req.method,
            &rewritten_uri,
            &req.headers,
            &req.body,
        )
        .await;
        hdrs.push(("X-Toksi-Consolidated-Via".to_string(), "headroom-8787".to_string()));
        return PreparedHeadroomRoute::Immediate((status, hdrs, resp_body));
    }

    let is_siagent_turn = req.headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("x-toksi-mode")
            || k.eq_ignore_ascii_case("x-toksi-repo")
            || (k.eq_ignore_ascii_case("x-toksi-agent")
                && v.trim().eq_ignore_ascii_case("toksi-siagent"))
    });
    if override_base_url.is_none() && is_siagent_turn {
        let ports = crate::config::resolved_ports();
        return PreparedHeadroomRoute::Forward {
            target_base: format!("http://127.0.0.1:{}", ports.ai_gateway),
            path,
            query,
        };
    }

    let (anthropic_url, openai_url) = real_upstream_urls();
    let (gemini_url_raw, cloudcode_url_raw) = proxy_upstream_gemini_urls();
    let gemini_url = if gemini_url_raw.is_empty() {
        "https://generativelanguage.googleapis.com".to_string()
    } else {
        gemini_url_raw
    };
    let cloudcode_url = if cloudcode_url_raw.is_empty() {
        "https://cloudcode-pa.googleapis.com".to_string()
    } else {
        cloudcode_url_raw
    };
    let aicode_url = proxy_upstream_aicode_url();
    let oauth_url = "https://oauth2.googleapis.com".to_string();
    let sts_url = "https://sts.googleapis.com".to_string();

    let is_google_request = path.starts_with("/v1internal")
        || path.starts_with("/v1alpha")
        || path.starts_with("/v1beta")
        || path.starts_with("/v1main")
        || path.starts_with("/v1/projects")
        || path.starts_with("/v1/models")
        || path.starts_with("/google.")
        || path.starts_with("/jetski.")
        || path.starts_with("/exa.")
        || path.contains("cloudcode")
        || path.contains("cloud.code")
        || path.contains("aicode")
        || path.contains("jetski")
        || path.contains("gemini")
        || path.contains("LoadCodeAssist")
        || path.contains("GetLoadCodeAssist")
        || path.contains("FetchLicenses")
        || path.contains("FetchUserInfo")
        || path.contains("GetUserInfo")
        || path.contains("FetchQuotaStatus")
        || path.contains("RetrieveUserQuota")
        || path.contains("FetchAvailableModels")
        || path.contains("CountTokens")
        || path.contains(":generateCode")
        || path.contains(":streamGenerateCode")
        || path.contains(":loadCodeContext")
        || path.contains(":loadMetadata")
        || path.contains(":generateMessage")
        || path.contains(":streamGenerateMessage")
        || path.contains(":generateContent")
        || path.contains(":streamGenerateContent")
        || req.headers.iter().any(|(k, v)| {
            let k_low = k.to_ascii_lowercase();
            k_low.starts_with("x-goog-")
                || k_low.starts_with("x-aicode-")
                || k_low == "connect-protocol-version"
                || (k_low == "content-type"
                    && (v.contains("grpc") || v.contains("connect") || v.contains("proto")))
                || (k_low == "authorization" && v.contains("ya29."))
        });

    let target_base = if let Some(explicit) = override_base_url {
        explicit
    } else if is_google_request {
        if path.starts_with("/google.gca.aicode")
            || path.starts_with("/v1main")
            || path.contains("aicode")
            || path.contains("FetchLicenses")
            || path.contains("FetchQuotaStatus")
        {
            aicode_url
        } else if path.starts_with("/oauth2") || path.starts_with("/token") {
            oauth_url
        } else if path.starts_with("/sts") {
            sts_url
        } else if path.starts_with("/v1beta")
            || path.starts_with("/v1/models")
            || (path.contains("gemini")
                && !path.contains("cloudcode")
                && !path.contains("cloud.code")
                && !path.contains("jetski"))
        {
            gemini_url
        } else {
            cloudcode_url
        }
    } else if path.starts_with("/v1/messages")
        || req
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("anthropic-version"))
    {
        anthropic_url
    } else {
        openai_url
    };

    PreparedHeadroomRoute::Forward {
        target_base,
        path,
        query,
    }
}

pub async fn dispatch_headroom_proxy_http_request(
    method: &str,
    raw_uri: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut req = super::byok_gateway::ParsedHttpRequest {
        method: method.to_string(),
        raw_uri: raw_uri.to_string(),
        headers: headers.to_vec(),
        body: body.to_vec(),
    };
    match prepare_headroom_proxy_route(&mut req).await {
        PreparedHeadroomRoute::Immediate(resp) => resp,
        PreparedHeadroomRoute::Forward {
            target_base,
            path,
            query,
        } => {
            crate::util::logger::L.info(&format!("[PROXY-IPC] {} {} -> {}", req.method, path, target_base));
            super::byok_gateway::forward_to_byok_target(
                &target_base,
                &req.method,
                &path,
                Some(&query),
                &req.headers,
                &req.body,
            )
            .await
        }
    }
}

async fn serve_headroom_connection(mut stream: tokio::net::TcpStream) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    loop {
        let Some(mut req) = super::byok_gateway::read_http_request(&mut stream).await? else {
            return Ok(());
        };

        let is_close_requested = req.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close")
        });

        match prepare_headroom_proxy_route(&mut req).await {
            PreparedHeadroomRoute::Immediate((status, headers, body)) => {
                super::byok_gateway::write_http_response(
                    &mut stream,
                    status,
                    super::byok_gateway::status_reason(status),
                    &headers,
                    &body,
                )
                .await?;
            }
            PreparedHeadroomRoute::Forward {
                target_base,
                path,
                query,
            } => {
                crate::util::logger::L.info(&format!("[PROXY] {} {} -> {}", req.method, path, target_base));
                if let Err(e) = super::byok_gateway::forward_streaming_to_byok_target(
                    &target_base,
                    &req.method,
                    &path,
                    Some(&query),
                    &req.headers,
                    &req.body,
                    &mut stream,
                )
                .await
                {
                    L.debug(&format!("forward_streaming error: {}", e));
                    break;
                }
            }
        }

        if is_close_requested {
            break;
        }
    }
    Ok(())
}

pub fn run_headroom_foreground(
    bin: &str,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if IS_WIN {
        return run_headroom_supervised(bin, args);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let pid = std::process::id();
        let identity = identify_process(pid)?;
        write_proxy_supervised_state(pid, bin, args, &[], &identity.start)?;
        let mut cmd = Command::new(bin);
        cmd.args(args);
        cmd.env_clear();
        for (k, v) in proxy_daemon_env() {
            cmd.env(k, v);
        }
        let err = cmd.exec();
        let _ = clear_proxy_supervised_state();
        return Err(err.into());
    }
    #[cfg(not(unix))]
    {
        run_headroom_supervised(bin, args)
    }
}

pub fn proxy_files() -> (String, String) {
    let root = headroom_paths_resolved().root;
    let pid_file = Path::new(&root)
        .join("proxy.pid")
        .to_string_lossy()
        .to_string();
    let log_file = Path::new(&root)
        .join("proxy.log")
        .to_string_lossy()
        .to_string();
    (pid_file, log_file)
}

pub fn proxy_supervised_file() -> String {
    Path::new(&headroom_paths_resolved().root)
        .join("proxy.supervised.json")
        .to_string_lossy()
        .to_string()
}

pub fn write_proxy_supervised_state(
    pid: u32,
    bin: &str,
    args: &[String],
    manager_args: &[String],
    start: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let state = ProxySupervisedState {
        pid,
        executable: bin.to_string(),
        args: args.to_vec(),
        start: start.to_string(),
        allowed_base_urls: headroom_allowed_base_urls(),
        manager_args: manager_args.to_vec(),
    };
    let data = serde_json::to_string(&state)?;
    write_file_atomic(proxy_supervised_file(), &data)?;
    Ok(())
}

pub fn clear_proxy_supervised_state() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match std::fs::remove_file(proxy_supervised_file()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub fn proxy_file_matches(path: &str, expected: Option<&str>) -> bool {
    let current = read_file_safe(path);
    current.as_deref() == expected
}

fn clear_proxy_state_with_runtime_if_unchanged(
    pid_file: &str,
    pid_raw: Option<&str>,
    supervised_raw: Option<&str>,
    clear_runtime: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if !pid_file.is_empty() && !proxy_file_matches(pid_file, pid_raw) {
        return Err(
            "proxy ownership record changed during cleanup \u{2014} refusing to remove replacement record"
                .into(),
        );
    }
    let supervised_path = proxy_supervised_file();
    if !proxy_file_matches(&supervised_path, supervised_raw) {
        return Err(
            "supervised proxy record changed during cleanup \u{2014} refusing to remove replacement record"
                .into(),
        );
    }
    if pid_raw.is_some()
        && let Err(e) = std::fs::remove_file(pid_file)
            && e.kind() != std::io::ErrorKind::NotFound {
                return Err(e.into());
            }
    if supervised_raw.is_some()
        && let Err(e) = std::fs::remove_file(&supervised_path)
            && e.kind() != std::io::ErrorKind::NotFound {
                return Err(e.into());
            }
    if clear_runtime {
        clear_proxy_runtime()?;
    }
    Ok(())
}

pub fn proxy_supervised_args_match(port: u16) -> bool {
    let Some(raw) = read_file_safe(proxy_supervised_file()) else {
        return false;
    };
    let Ok(state) = serde_json::from_str::<ProxySupervisedState>(&raw) else {
        return false;
    };
    if state.pid == 0 || state.executable.is_empty() || state.start.is_empty() {
        return false;
    }
    let Ok(identity) = identify_process(state.pid) else {
        return false;
    };
    let check_args = if !state.manager_args.is_empty() {
        &state.manager_args
    } else {
        &state.args
    };
    let want = proxy_args_from_runtime(port);
    let strip_serve = |args: &[String]| -> Vec<String> {
        args.iter().filter(|a| a.as_str() != "serve").cloned().collect()
    };
    let args_match = state.args == want || strip_serve(&state.args) == strip_serve(&want);
    identity.start == state.start
        && identity.matches(&state.executable, check_args)
        && args_match
}

fn proxy_start_lock_path() -> String {
    Path::new(&headroom_paths_resolved().root)
        .join("proxy.start.lock")
        .to_string_lossy()
        .to_string()
}

fn proxy_lifecycle_lock_path() -> String {
    Path::new(&toksi_data_dir())
        .join("proxy.lifecycle.lock")
        .to_string_lossy()
        .to_string()
}

pub struct ProxyLockGuard {
    path: String,
    token: String,
}

impl ProxyLockGuard {
    pub fn release(self) {
        drop(self);
    }
}

impl Drop for ProxyLockGuard {
    fn drop(&mut self) {
        if let Ok(content) = std::fs::read_to_string(&self.path)
            && content == self.token {
                let _ = std::fs::remove_file(&self.path);
            }
    }
}

pub fn acquire_proxy_start_lock() -> Result<ProxyLockGuard, Box<dyn std::error::Error + Send + Sync>>
{
    acquire_proxy_lock(&proxy_start_lock_path())
}

pub fn acquire_proxy_lifecycle_lock(
) -> Result<ProxyLockGuard, Box<dyn std::error::Error + Send + Sync>> {
    acquire_proxy_lock(&proxy_lifecycle_lock_path())
}

fn acquire_proxy_lock(
    path: &str,
) -> Result<ProxyLockGuard, Box<dyn std::error::Error + Send + Sync>> {
    if let Some(parent) = Path::new(path).parent() {
        ensure_dir(parent)?;
    }
    let deadline = Instant::now() + PROXY_START_LOCK_WAIT;
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let token = format!("{}-{}", std::process::id(), nanos);

    loop {
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(mut f) => {
                if let Err(err) = f.write_all(token.as_bytes()) {
                    drop(f);
                    let _ = std::fs::remove_file(path);
                    return Err(err.into());
                }
                if let Err(err) = f.sync_all() {
                    drop(f);
                    let _ = std::fs::remove_file(path);
                    return Err(err.into());
                }
                return Ok(ProxyLockGuard {
                    path: path.to_string(),
                    token,
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Ok(meta) = std::fs::metadata(path)
                    && let Ok(modified) = meta.modified()
                        && let Ok(age) = SystemTime::now().duration_since(modified)
                            && age > PROXY_START_LOCK_STALE {
                                let stale = format!("{}.stale.{}", path, nanos);
                                if std::fs::rename(path, &stale).is_ok() {
                                    let _ = std::fs::remove_file(&stale);
                                    continue;
                                }
                            }
                if Instant::now() >= deadline {
                    return Err("timed out waiting for another proxy start to finish".into());
                }
                std::thread::sleep(PROXY_POLL_INTERVAL);
            }
            Err(err) => return Err(err.into()),
        }
    }
}

pub fn proxy_args_match_recorded(port: u16) -> bool {
    let (pid_file, _) = proxy_files();
    let Some(raw) = read_file_safe(&pid_file) else {
        return false;
    };
    let Ok(record) = serde_json::from_str::<ProxyOwnership>(&raw) else {
        return false;
    };
    if record.pid == 0
        || record.executable.is_empty()
        || record.start_fingerprint.is_empty()
        || record.args.is_empty()
    {
        return false;
    }
    let Ok(identity) = identify_process(record.pid) else {
        return false;
    };
    if !identity.matches_record(&record) {
        return false;
    }
    let want = proxy_args_from_runtime(port);
    if record.args == want {
        return true;
    }
    let strip_serve = |args: &[String]| -> Vec<String> {
        args.iter().filter(|a| a.as_str() != "serve").cloned().collect()
    };
    if strip_serve(&record.args) == strip_serve(&want) {
        return true;
    }
    record.args.len() > want.len() && record.args[record.args.len() - want.len()..] == want[..]
}

pub fn proxy_allowed_base_urls_match_recorded() -> bool {
    let (pid_file, _) = proxy_files();
    let Ok(current_allowed) = headroom_allowed_base_urls_checked() else {
        return false;
    };
    if let Some(raw) = read_file_safe(&pid_file) {
        let Ok(record) = serde_json::from_str::<ProxyOwnership>(&raw) else {
            return false;
        };
        if record.allowed_base_urls.is_empty() || record.allowed_base_urls != current_allowed {
            return false;
        }
    }
    if let Some(raw) = read_file_safe(proxy_supervised_file()) {
        let Ok(state) = serde_json::from_str::<ProxySupervisedState>(&raw) else {
            return false;
        };
        if state.allowed_base_urls.is_empty() || state.allowed_base_urls != current_allowed {
            return false;
        }
    }
    true
}

pub fn proxy_owned_process_live() -> bool {
    let (pid_file, _) = proxy_files();
    if let Some(raw) = read_file_safe(&pid_file)
        && let Ok(record) = serde_json::from_str::<ProxyOwnership>(&raw)
            && record.pid > 0
                && !record.executable.is_empty()
                && !record.args.is_empty()
                && !record.start_fingerprint.is_empty()
                && let Ok(identity) = identify_process(record.pid)
                    && identity.matches_record(&record) {
                        return true;
                    }
    let Some(raw) = read_file_safe(proxy_supervised_file()) else {
        return false;
    };
    let Ok(state) = serde_json::from_str::<ProxySupervisedState>(&raw) else {
        return false;
    };
    if state.pid == 0
        || state.executable.is_empty()
        || state.args.is_empty()
        || state.start.is_empty()
    {
        return false;
    }
    let check_args = if !state.manager_args.is_empty() {
        &state.manager_args
    } else {
        &state.args
    };
    let Ok(identity) = identify_process(state.pid) else {
        return false;
    };
    identity.start == state.start && identity.matches(&state.executable, check_args)
}

pub fn start_proxy() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _ = set_proxy_routing_enabled(true);
    headroom_allowed_base_urls_checked()
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy allowlist configuration: {}", e).into() })?;

    let _lock = acquire_proxy_start_lock()
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy start: {}", e).into() })?;

    let byok_needed = byok_routes_configured();
    let mut byok_started = false;
    if byok_needed {
        byok_started = !byok_gateway_live();
        start_byok_gateway()
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("BYOK gateway start: {}", e).into() })?;
    }

    let result = start_proxy_locked();
    if result.is_err() && byok_started {
        let _ = stop_byok_gateway();
    }
    result
}

fn start_proxy_locked() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    cleanup_legacy_route_state();

    let port = proxy_port();
    let args = proxy_args(port);
    let (pid_file, log_file) = proxy_files();

    let stop_requested = proxy_stop_requested()
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy stop state: {}", e).into() })?;
    if stop_requested {
        if proxy_owned_process_live() {
            return Err("headroom proxy stop is in progress".into());
        }
        clear_proxy_stop_request()
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy stale stop state: {}", e).into() })?;
    }

    let running = proxy_running();
    let owned = proxy_owned_process_live();
    if running || owned {
        let args_match = proxy_args_match_recorded(port) || proxy_supervised_args_match(port);
        if args_match && proxy_allowed_base_urls_match_recorded() {
            persist_proxy_runtime(port)
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy runtime record: {}", e).into() })?;
            L.sub(&format!("headroom proxy already running on {}", proxy_url()));
            return Ok(());
        }
        if !owned {
            return Err("headroom proxy is running without toksi ownership \u{2014} refusing to replace".into());
        }
        if !args_match {
            return Err("headroom proxy is running with stale arguments \u{2014} refusing to replace".into());
        }
        L.sub("headroom proxy allowlist updated \u{2014} restarting proxy");
        stop_headroom_daemon()
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("stopping stale headroom proxy: {}", e).into() })?;
        cleanup_legacy_route_state();
    }

    let bin = resolve_headroom_bin();
    if bin.is_empty() {
        return Err("headroom binary not found \u{2014} install headroom first (run `toksi`)".into());
    }
    if !process_identity_supported() {
        return Err("headroom proxy lifecycle is unsupported on this platform: trustworthy process identity is unavailable".into());
    }
    if let Some(parent) = Path::new(&log_file).parent() {
        ensure_dir(parent)?;
    }

    let log = File::create(&log_file)?;
    let log_err = log.try_clone()?;

    let mut cmd = Command::new(&bin);
    cmd.args(&args);
    cmd.env_clear();
    for (k, v) in proxy_daemon_env() {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::from(log)).stderr(Stdio::from(log_err));

    let child = spawn_detached(&mut cmd)
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy failed to start: {}", e).into() })?;
    let pid = child.id();

    let identity = match verify_identity_with_retry(pid, &bin, &args) {
        Ok(id) => id,
        Err((partial, err)) => {
            let msg: Box<dyn std::error::Error + Send + Sync> = format!(
                "headroom proxy startup identity unavailable; refusing to signal pid {}: {}",
                pid, err
            )
            .into();
            if partial.executable.is_empty() {
                return Err(cleanup_unverified_child(pid, msg));
            }
            return Err(msg);
        }
    };

    if let Err(err) = write_proxy_ownership(
        &pid_file,
        &ProxyOwnership {
            pid,
            executable: identity.executable.clone(),
            args: identity.args.clone(),
            start_fingerprint: identity.start.clone(),
            allowed_base_urls: headroom_allowed_base_urls(),
        },
    ) {
        return Err(rollback_proxy_with_identity(
            pid,
            &pid_file,
            Some(&identity),
            format!("headroom proxy ownership record: {}", err).into(),
        ));
    }

    L.sub(&format!(
        "headroom proxy on {} (semantic cache off; log: {})",
        proxy_url(),
        log_file
    ));

    let deadline = Instant::now() + PROXY_READY_TIMEOUT;
    while Instant::now() < deadline {
        if let Ok(current) = identify_process(pid)
            && proxy_live_z_timeout(PROXY_PROBE_TIMEOUT)
                && current.equal(&identity)
                && current.matches(&bin, &args)
            {
                if let Err(err) = persist_proxy_runtime(port) {
                    return Err(rollback_proxy_with_identity(
                        pid,
                        &pid_file,
                        Some(&identity),
                        format!("headroom proxy runtime record: {}", err).into(),
                    ));
                }
                L.ok("headroom proxy ready");
                return Ok(());
            }
        std::thread::sleep(PROXY_POLL_INTERVAL);
    }

    Err(rollback_proxy_with_identity(
        pid,
        &pid_file,
        Some(&identity),
        format!(
            "headroom proxy did not become ready within {:?} \u{2014} see {}",
            PROXY_READY_TIMEOUT, log_file
        )
        .into(),
    ))
}

pub fn cleanup_unverified_child(
    pid: u32,
    cause: Box<dyn std::error::Error + Send + Sync>,
) -> Box<dyn std::error::Error + Send + Sync> {
    if let Err(err) = kill_process(pid) {
        return format!("{}; cleanup kill for pid {}: {}", cause, pid, err).into();
    }
    cause
}

pub fn restore_proxy_after_autostart_rollback(
    was_running: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if !was_running {
        return Ok(());
    }
    start_proxy()
}

pub fn verify_identity_with_retry(
    pid: u32,
    bin: &str,
    args: &[String],
) -> Result<ProcessIdentityInfo, (ProcessIdentityInfo, Box<dyn std::error::Error + Send + Sync>)> {
    let mut last_err: Option<Box<dyn std::error::Error + Send + Sync>> = None;
    let deadline = Instant::now() + PROXY_IDENTITY_TIMEOUT;
    while Instant::now() < deadline {
        match identify_process(pid) {
            Ok(identity) => {
                if !identity.matches(bin, args) {
                    return Err((
                        identity,
                        "headroom proxy identity could not be verified".into(),
                    ));
                }
                return Ok(identity);
            }
            Err(err) => {
                last_err = Some(err);
                std::thread::sleep(PROXY_POLL_INTERVAL);
            }
        }
    }
    let err_msg = last_err
        .map(|e| e.to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "process not found or exited".to_string());
    Err((
        ProcessIdentityInfo::default(),
        format!("headroom proxy identity could not be verified: {}", err_msg).into(),
    ))
}

fn provider_env_var() -> &'static str {
    "TOKSI_PROXY_PROVIDER"
}

pub fn persist_proxy_runtime(port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (anthropic, openai) = real_upstream_urls();
    let (gemini, cloudcode) = proxy_upstream_gemini_urls();
    let provider = if let Ok(v) = std::env::var(provider_env_var()) {
        v.trim().to_string()
    } else if let Some(st) = read_proxy_runtime() {
        st.provider
    } else {
        String::new()
    };

    let p = ProxyRuntime {
        port,
        anthropic_api_url: anthropic,
        openai_api_url: openai,
        gemini_api_url: gemini,
        cloudcode_api_url: cloudcode,
        provider,
    };
    save_headroom_proxy_runtime(&p)
}

pub fn stop_headroom_daemon() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    stop_headroom_daemon_with_runtime(true)
}

pub fn stop_headroom_daemon_for_handoff() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    stop_headroom_daemon_with_runtime(false)
}

/// Stops the daemon while retaining a managed supervisor configuration for
/// rollback to its prior inactive state.
pub fn stop_proxy_preserving_autostart() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _lock = acquire_proxy_start_lock()
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy rollback stop: {}", e).into() })?;
    stop_headroom_daemon_for_handoff()
}

fn stop_headroom_daemon_with_runtime(
    clear_runtime: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (pid_file, _) = proxy_files();
    let supervised_raw = read_file_safe(proxy_supervised_file());
    let Some(raw) = read_file_safe(&pid_file) else {
        return stop_supervised_daemon_with_runtime(clear_runtime);
    };
    let Ok(record) = serde_json::from_str::<ProxyOwnership>(&raw) else {
        return Err(format!(
            "invalid proxy ownership record {} \u{2014} refusing to stop",
            pid_file
        )
        .into());
    };
    if record.pid == 0
        || record.executable.is_empty()
        || record.args.is_empty()
        || record.start_fingerprint.is_empty()
    {
        return Err(format!(
            "invalid proxy ownership record {} \u{2014} refusing to stop",
            pid_file
        )
        .into());
    }

    match identify_process(record.pid) {
        Err(_) => {
            if proxy_supervised_args_match(proxy_port_from_runtime()) {
                if !proxy_file_matches(&pid_file, Some(&raw))
                    || !proxy_file_matches(&proxy_supervised_file(), supervised_raw.as_deref())
                {
                    return Err("proxy ownership record changed during stale cleanup \u{2014} refusing to remove replacement record".into());
                }
                stop_supervised_daemon_with_runtime(false)?;
                if read_file_safe(&pid_file).as_deref() != Some(raw.as_str()) {
                    return Err("proxy ownership record changed during stale cleanup \u{2014} refusing to remove replacement record".into());
                }
                if let Err(err) = std::fs::remove_file(&pid_file)
                    && err.kind() != std::io::ErrorKind::NotFound {
                        return Err(format!(
                            "remove stale proxy ownership record {}: {}",
                            pid_file, err
                        )
                        .into());
                    }
                if clear_runtime {
                    clear_proxy_runtime()?;
                }
                return Ok(());
            }
            if process_gone(record.pid) {
                L.sub("headroom proxy already stopped \u{2014} removing stale ownership record");
                clear_proxy_state_with_runtime_if_unchanged(
                    &pid_file,
                    Some(&raw),
                    supervised_raw.as_deref(),
                    clear_runtime,
                )
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                    format!(
                        "headroom proxy already stopped but state could not be cleared: {}",
                        e
                    )
                    .into()
                })?;
                return Ok(());
            }
            return Err(format!(
                "proxy pid {} identity could not be verified \u{2014} refusing to stop",
                record.pid
            )
            .into());
        }
        Ok(identity) => {
            if !identity.matches_record(&record) {
                if proxy_supervised_args_match(proxy_port_from_runtime()) {
                    if !proxy_file_matches(&pid_file, Some(&raw))
                        || !proxy_file_matches(&proxy_supervised_file(), supervised_raw.as_deref())
                    {
                        return Err("proxy ownership record changed during stale cleanup \u{2014} refusing to remove replacement record".into());
                    }
                    stop_supervised_daemon_with_runtime(false)?;
                    if read_file_safe(&pid_file).as_deref() != Some(raw.as_str()) {
                        return Err("proxy ownership record changed during stale cleanup \u{2014} refusing to remove replacement record".into());
                    }
                    if let Err(err) = std::fs::remove_file(&pid_file)
                        && err.kind() != std::io::ErrorKind::NotFound {
                            return Err(format!(
                                "remove stale proxy ownership record {}: {}",
                                pid_file, err
                            )
                            .into());
                        }
                    if clear_runtime {
                        clear_proxy_runtime()?;
                    }
                    return Ok(());
                }
                return Err(format!(
                    "proxy pid {} identity could not be verified \u{2014} refusing to stop",
                    record.pid
                )
                .into());
            }
        }
    }

    kill_process(record.pid)
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("failed to stop headroom proxy pid {}: {}", record.pid, e).into() })?;

    let deadline = Instant::now() + PROXY_STOP_TIMEOUT;
    while Instant::now() < deadline {
        if process_gone(record.pid) && !proxy_live_z_timeout(PROXY_PROBE_TIMEOUT) {
            clear_proxy_state_with_runtime_if_unchanged(
                &pid_file,
                Some(&raw),
                supervised_raw.as_deref(),
                clear_runtime,
            )
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                format!("headroom proxy stopped but state could not be cleared: {}", e).into()
            })?;
            L.ok("headroom proxy stopped");
            return Ok(());
        }
        std::thread::sleep(PROXY_POLL_INTERVAL);
    }

    Err(format!("headroom proxy did not stop (pid {})", record.pid).into())
}

fn stop_supervised_daemon_with_runtime(
    clear_runtime: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let supervised_path = proxy_supervised_file();
    let Some(raw) = read_file_safe(&supervised_path) else {
        return Ok(());
    };
    let Ok(state) = serde_json::from_str::<ProxySupervisedState>(&raw) else {
        return Err("invalid supervised proxy record \u{2014} refusing to stop".into());
    };
    if state.pid == 0
        || state.executable.is_empty()
        || state.args.is_empty()
        || state.start.is_empty()
    {
        return Err("invalid supervised proxy record \u{2014} refusing to stop".into());
    }

    let valid = identify_process(state.pid)
        .map(|id| id.start == state.start && id.matches(&state.executable, &state.args))
        .unwrap_or(false);
    if !valid {
        if process_gone(state.pid) {
            clear_proxy_state_with_runtime_if_unchanged("", None, Some(&raw), clear_runtime)
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                    format!(
                        "supervised proxy stopped but state could not be cleared: {}",
                        e
                    )
                    .into()
                })?;
            return Ok(());
        }
        return Err(format!(
            "supervised proxy pid {} identity could not be verified \u{2014} refusing to stop",
            state.pid
        )
        .into());
    }

    kill_process(state.pid)
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("failed to stop supervised proxy pid {}: {}", state.pid, e).into() })?;

    let deadline = Instant::now() + PROXY_STOP_TIMEOUT;
    while Instant::now() < deadline {
        if process_gone(state.pid) && !proxy_live_z_timeout(PROXY_PROBE_TIMEOUT) {
            clear_proxy_state_with_runtime_if_unchanged("", None, Some(&raw), clear_runtime)
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                    format!(
                        "supervised proxy stopped but state could not be cleared: {}",
                        e
                    )
                    .into()
                })?;
            return Ok(());
        }
        std::thread::sleep(PROXY_POLL_INTERVAL);
    }

    Err(format!("supervised proxy did not stop (pid {})", state.pid).into())
}

pub fn stop_proxy() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _lock = acquire_proxy_start_lock()
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy stop: {}", e).into() })?;

    let res = stop_proxy_locked();
    let _ = stop_byok_gateway();
    res
}

fn stop_proxy_locked() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    request_proxy_stop()
        .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("headroom proxy stop request: {}", e).into() })?;

    if let Err(err) = disable_proxy_autostart() {
        cleanup_legacy_route_state();
        let _ = clear_proxy_stop_request();
        return Err(err);
    }

    let mut err = stop_headroom_daemon();
    if err.is_ok()
        && let Err(stop_err) = clear_proxy_stop_request() {
            err = Err(stop_err);
        }
    if err.is_ok()
        && let Err(runtime_err) = clear_proxy_runtime() {
            err = Err(runtime_err);
        }
    cleanup_legacy_route_state();
    err
}

pub fn clear_proxy_runtime() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    clear_headroom_proxy_runtime()?;
    Ok(())
}

/// Removes the retired per-key route proxy state.
pub fn cleanup_legacy_route_state() {
    let root = headroom_paths_resolved().root;
    let pid_file = Path::new(&root).join("proxy.route.pid");
    if let Some(raw) = read_file_safe(&pid_file) {
        if let Ok(pid) = raw.trim().parse::<u32>()
            && pid > 0 && process_identity_supported()
                && let Ok(identity) = identify_process(pid)
                    && identity.args.first().map(|s| s.as_str()) == Some("__route-proxy-serve") {
                        let _ = kill_process(pid);
                    }
        let _ = std::fs::remove_file(&pid_file);
    }
    let _ = std::fs::remove_file(Path::new(&root).join("proxy.routes.json"));
    let _ = std::fs::remove_file(Path::new(&root).join("proxy.route.log"));
}

pub fn write_proxy_ownership(
    path: &str,
    record: &ProxyOwnership,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let data = serde_json::to_string(record)?;
    write_file_atomic(path, &data)?;
    Ok(())
}

pub fn rollback_proxy(
    pid: u32,
    pid_file: &str,
    cause: Box<dyn std::error::Error + Send + Sync>,
) -> Box<dyn std::error::Error + Send + Sync> {
    rollback_proxy_with_identity(pid, pid_file, None, cause)
}

pub fn rollback_proxy_with_identity(
    pid: u32,
    pid_file: &str,
    expected: Option<&ProcessIdentityInfo>,
    cause: Box<dyn std::error::Error + Send + Sync>,
) -> Box<dyn std::error::Error + Send + Sync> {
    let pid_raw = read_file_safe(pid_file);
    let supervised_path = proxy_supervised_file();
    let supervised_raw = read_file_safe(&supervised_path);

    if let Some(exp) = expected
        && !exp.executable.is_empty() {
            match identify_process(pid) {
                Ok(current) if current.equal(exp) => {}
                _ => return cause,
            }
        }

    if let Err(err) = kill_process(pid) {
        return format!("{}; rollback kill for pid {}: {}", cause, pid, err).into();
    }

    if !proxy_file_matches(pid_file, pid_raw.as_deref())
        || !proxy_file_matches(&supervised_path, supervised_raw.as_deref())
    {
        return format!(
            "{}; proxy ownership record changed during rollback \u{2014} refusing to remove replacement record",
            cause
        )
        .into();
    }

    if pid_raw.is_some()
        && let Err(err) = std::fs::remove_file(pid_file)
            && err.kind() != std::io::ErrorKind::NotFound {
                return format!("{}; rollback record removal: {}", cause, err).into();
            }
    if supervised_raw.is_some()
        && let Err(err) = std::fs::remove_file(&supervised_path)
            && err.kind() != std::io::ErrorKind::NotFound {
                return format!("{}; {}", cause, err).into();
            }
    cause
}
