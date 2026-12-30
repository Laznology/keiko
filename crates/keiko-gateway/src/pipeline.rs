//! Pipeline request chat: auth key → budget → rate limit → resolusi model/combo →
//! penghemat token → loop kandidat (model) × akun (koneksi) dengan fallback dan
//! cooldown → terjemah respons/stream → catat log, biaya, budget dan metrik.
//!
//! Padanan alur `src/sse/handlers/chat.js` + `open-sse/handlers/chatCore.js` di 9router asli.

use axum::body::Body;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use tracing::Instrument;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

use keiko_core::combo::{self, Strategy};
use keiko_core::errors::{classify, openai_error, Action};
use keiko_core::model::{resolve, Resolved};
use keiko_core::sse::SseParser;
use keiko_core::translate::{self, Format, StreamDecoder, StreamEncoder};
use keiko_core::usage::{estimate_tokens, Usage};

use crate::auth::VirtualKey;
use crate::budget::{self, BudgetCtx, BudgetState};
use crate::executor;
use crate::logs::{truncate, Attempt, LogRecord};
use crate::state::{AppState, Connection, Runtime};

/// Instruksi sistem "caveman" (padanan open-sse/rtk/caveman.js): minta jawaban ringkas.
pub const CAVEMAN_PROMPT: &str = "Answer tersely. No preamble, no restating the question, no closing summary. Prefer short sentences and code over prose.";

/// Konteks satu request klien.
#[derive(Clone)]
pub struct ReqCtx {
    pub key: Option<Arc<VirtualKey>>,
    pub trace_id: String,
    pub endpoint: String,
    pub client_format: Format,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
    pub headers_json: Value,
    pub raw_body: Bytes,
    pub token_saver: bool,
    pub start: Instant,
    pub span: tracing::Span,
    /// Path endpoint OpenAI selain chat (embeddings, images, audio) untuk mode passthrough.
    pub passthrough_path: Option<String>,
    /// Pengguna dashboard untuk request playground, yang datang tanpa virtual key.
    pub actor: Option<Actor>,
}

/// Pengguna dashboard yang memanggil model lewat playground.
#[derive(Clone, Copy, Debug)]
pub struct Actor {
    pub user_id: Uuid,
    pub org_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub provider: String,
    pub model: String,
}

/// Upstream yang berhasil menjawab 2xx (body belum dibaca).
pub struct Success {
    pub cand: Candidate,
    pub conn_id: Option<Uuid>,
    pub upstream_format: Format,
    /// Format event di dalam stream NDJSON untuk upstream yang memakai amplop Zed;
    /// `None` berarti stream SSE/JSON biasa dalam format `upstream_format`.
    pub event_format: Option<Format>,
    pub resp: reqwest::Response,
    pub sent_at: Instant,
    /// Reasoning level sent upstream, after fitting it to the model.
    pub reasoning: Option<String>,
}

pub struct Failure {
    pub status: u16,
    pub message: String,
}

/// Bentuk error sesuai format klien.
pub fn error_body(fmt: &Format, status: u16, msg: &str) -> Value {
    match fmt {
        Format::Claude => {
            let ty = match status {
                401 => "authentication_error",
                403 => "permission_error",
                404 => "not_found_error",
                429 => "rate_limit_error",
                400 | 402 => "invalid_request_error",
                529 => "overloaded_error",
                _ => "api_error",
            };
            json!({"type": "error", "error": {"type": ty, "message": msg}})
        }
        Format::Gemini => json!({"error": {"code": status, "message": msg, "status": match status { 400 => "INVALID_ARGUMENT", 401 => "UNAUTHENTICATED", 403 => "PERMISSION_DENIED", 404 => "NOT_FOUND", 429 => "RESOURCE_EXHAUSTED", _ => "INTERNAL" }}}),
        _ => openai_error(status, msg),
    }
}

pub fn error_response(ctx: &ReqCtx, status: u16, msg: &str) -> Response {
    let mut r = (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY), axum::Json(error_body(&ctx.client_format, status, msg))).into_response();
    if let Ok(v) = HeaderValue::from_str(&ctx.trace_id) {
        r.headers_mut().insert("x-keiko-trace-id", v);
    }
    r
}

fn base_log(state: &AppState, ctx: &ReqCtx, requested: &str, stream: bool) -> LogRecord {
    let rt = state.rt();
    let (req_body, raw) = if rt.settings.log_request_bodies {
        let (t, _) = truncate(&String::from_utf8_lossy(&ctx.raw_body), rt.settings.log_max_body_bytes);
        match serde_json::from_slice::<Value>(&ctx.raw_body) {
            Ok(v) if ctx.raw_body.len() <= rt.settings.log_max_body_bytes => (Some(v), None),
            _ => (None, Some(t)),
        }
    } else {
        (None, None)
    };
    LogRecord {
        id: Uuid::new_v4(),
        trace_id: Some(ctx.trace_id.clone()),
        org_id: ctx.key.as_ref().map(|k| k.org_id).or(ctx.actor.map(|a| a.org_id)),
        key_id: ctx.key.as_ref().map(|k| k.id),
        user_id: ctx.key.as_ref().and_then(|k| k.owner_user_id).or(ctx.actor.map(|a| a.user_id)),
        team_id: ctx.key.as_ref().and_then(|k| k.team_id),
        project_id: ctx.key.as_ref().and_then(|k| k.project_id),
        endpoint: ctx.endpoint.clone(),
        client_format: ctx.client_format.as_str().to_string(),
        requested_model: Some(requested.to_string()),
        stream,
        request_headers: ctx.headers_json.clone(),
        request_body: req_body,
        request_body_raw: raw,
        client_ip: ctx.client_ip.clone(),
        user_agent: ctx.user_agent.clone(),
        ..Default::default()
    }
}

/// Cakupan budget request: dari virtual key, atau dari organisasi dan pengguna playground.
pub fn budget_ctx(ctx: &ReqCtx) -> Option<BudgetCtx> {
    let by_key = ctx.key.as_ref().map(|k: &Arc<VirtualKey>| BudgetCtx { org_id: Some(k.org_id), key_id: Some(k.id), user_id: k.owner_user_id, team_id: k.team_id, project_id: k.project_id });
    by_key.or_else(|| ctx.actor.map(|a| BudgetCtx { org_id: Some(a.org_id), key_id: None, user_id: Some(a.user_id), team_id: None, project_id: None }))
}

/// Ekspansi nama model menjadi kandidat (provider, model) dan info combo.
pub fn expand(rt: &Runtime, state: &AppState, requested: &str, extra_models: &[String]) -> (Vec<Candidate>, Option<String>, Strategy, Value) {
    let combos = rt.combo_names();
    let members_map = rt.combo_members();
    let to_cands = |name: &str| -> Vec<Candidate> {
        match resolve(name, &rt.catalog, &rt.aliases, &combos) {
            Resolved::Direct { provider, model } => vec![Candidate { provider, model }],
            Resolved::Combo(c) => combo::flatten(&c, &members_map)
                .into_iter()
                .filter_map(|m| match resolve(&m, &rt.catalog, &rt.aliases, &combos) {
                    Resolved::Direct { provider, model } => Some(Candidate { provider, model }),
                    Resolved::Combo(_) => None,
                })
                .collect(),
        }
    };
    if !extra_models.is_empty() {
        let mut all = to_cands(requested);
        for m in extra_models {
            all.extend(to_cands(m));
        }
        return (all, None, Strategy::Fallback, Value::Null);
    }
    match resolve(requested, &rt.catalog, &rt.aliases, &combos) {
        Resolved::Direct { provider, model } => (vec![Candidate { provider, model }], None, Strategy::Fallback, Value::Null),
        Resolved::Combo(name) => {
            let def = rt.combos.get(&name).cloned();
            let Some(def) = def else { return (vec![], Some(name), Strategy::Fallback, Value::Null) };
            let weights: HashMap<String, f64> = def.config.get("weights").and_then(|w| serde_json::from_value(w.clone()).ok()).unwrap_or_default();
            let cost_of = |m: &str| match to_cands(m).first() {
                Some(c) => rt.pricing.unit_cost(&c.provider, &c.model),
                None => f64::MAX,
            };
            let lat_of = |m: &str| match to_cands(m).first() {
                Some(c) => state.latency_ewma.get(&format!("{}/{}", c.provider, c.model)).map(|v| *v).unwrap_or(0.0),
                None => f64::MAX,
            };
            let ordered = {
                let mut rr = state.combo_rr.entry(name.clone()).or_default();
                combo::order_members(&def.models, def.strategy, &mut rr, rt.settings.combo_sticky_round_robin_limit, &weights, &cost_of, &lat_of)
            };
            let mut out = Vec::new();
            for m in ordered {
                for c in to_cands(&m) {
                    if !out.iter().any(|x: &Candidate| x.provider == c.provider && x.model == c.model) {
                        out.push(c);
                    }
                }
            }
            (out, Some(name), def.strategy, def.config)
        }
    }
}

fn ordered_connections(state: &AppState, rt: &Runtime, provider: &str, model: &str) -> (Vec<Option<Connection>>, bool) {
    let all = rt.connections.get(provider).cloned().unwrap_or_default();
    if all.is_empty() {
        let keyless = rt.catalog.get(provider).map(|p| p.auth_type == "none").unwrap_or(false);
        return (if keyless { vec![None] } else { vec![] }, false);
    }
    let avail: Vec<Connection> = all.iter().filter(|c| !state.is_cooling(&c.id, model)).cloned().collect();
    if avail.is_empty() {
        return (vec![], true);
    }
    let mut v = avail;
    if rt.settings.account_strategy == "round-robin" && v.len() > 1 {
        let mut rr = state.conn_rr.entry(provider.to_string()).or_default();
        let limit = rt.settings.sticky_round_robin_limit.max(1);
        if rr.used >= limit {
            rr.start = (rr.start + 1) % v.len();
            rr.used = 0;
        }
        rr.used += 1;
        let s = rr.start % v.len();
        v.rotate_left(s);
    }
    (v.into_iter().map(Some).collect(), false)
}

/// Coba kandidat satu per satu, dan tiap kandidat mencoba akun-akunnya,
/// sampai ada upstream yang menjawab 2xx.
#[allow(clippy::too_many_arguments)]
pub async fn attempt_all(
    state: &AppState,
    ctx: &ReqCtx,
    requested: &str,
    cands: &[Candidate],
    client_fmt: &Format,
    client_body: &Value,
    stream: bool,
    budgets: &[BudgetState],
    attempts: &mut Vec<Attempt>,
) -> Result<Success, Failure> {
    let rt = state.rt();
    let mut last = Failure { status: 503, message: "tidak ada provider yang tersedia untuk model ini".into() };
    let mut translated: HashMap<String, Result<Value, String>> = HashMap::new();
    let wanted = if ctx.passthrough_path.is_none() { keiko_core::reasoning::requested(client_fmt, client_body) } else { None };
    for cand in cands {
        if let Some(k) = &ctx.key {
            if !k.allows_model(requested, Some(&cand.provider), Some(&cand.model)) {
                attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 403, error: Some("model tidak diizinkan untuk key ini".into()), ..Default::default() });
                last = Failure { status: 403, message: format!("key ini tidak diizinkan memakai {}/{}", cand.provider, cand.model) };
                continue;
            }
        }
        if !rt.provider_enabled(&cand.provider) {
            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 403, error: Some("provider dinonaktifkan".into()), ..Default::default() });
            last = Failure { status: 403, message: format!("provider {} sedang dinonaktifkan", cand.provider) };
            continue;
        }
        if rt.disabled.contains(&(cand.provider.clone(), cand.model.clone())) {
            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 404, error: Some("model dinonaktifkan".into()), ..Default::default() });
            continue;
        }
        if let Err(e) = budget::check_model(budgets, &cand.provider, &cand.model) {
            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 402, error: Some(e.message()), ..Default::default() });
            last = Failure { status: 402, message: e.message() };
            continue;
        }
        let Some(pdef) = rt.catalog.get(&cand.provider).cloned() else {
            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 404, error: Some("provider tidak dikenal".into()), ..Default::default() });
            last = Failure { status: 404, message: format!("provider '{}' tidak dikenal", cand.provider) };
            continue;
        };
        let up_fmt = pdef.wire_format();
        let systemone = ctx.passthrough_path.as_deref() == Some(crate::systemone::PATH);
        if systemone && !crate::systemone::supports(&pdef.id) {
            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 501, error: Some("provider tidak punya jalur System One".into()), ..Default::default() });
            last = Failure { status: 501, message: format!("provider {} tidak mendukung System One", pdef.id) };
            continue;
        }
        if ctx.passthrough_path.is_some() && !systemone && !matches!(up_fmt, Format::Openai | Format::Ollama) {
            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 501, error: Some("endpoint ini hanya untuk provider OpenAI-compatible".into()), ..Default::default() });
            last = Failure { status: 501, message: format!("provider {} tidak mendukung endpoint {}", pdef.id, ctx.endpoint) };
            continue;
        }
        let body_up = if systemone {
            Ok(client_body.clone())
        } else {
            translated
            .entry(up_fmt.as_str().to_string())
            .or_insert_with(|| translate::translate_request(client_fmt, &up_fmt, client_body.clone()).map_err(|e| e.to_string()))
            .clone()
        };
        let mut body_up = match body_up {
            Ok(b) => b,
            Err(e) => {
                attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 501, error: Some(e.clone()), ..Default::default() });
                last = Failure { status: 501, message: e };
                continue;
            }
        };
        let applied = if systemone { keiko_core::reasoning::Applied::Untouched } else { keiko_core::reasoning::apply(client_fmt, &up_fmt, wanted.as_deref(), rt.catalog.model_meta(&pdef.id, &cand.model).as_ref(), &mut body_up) };
        let mut reasoning_sent = match applied {
            keiko_core::reasoning::Applied::Level { sent, .. } => Some(sent),
            keiko_core::reasoning::Applied::Removed => Some("unsupported".into()),
            keiko_core::reasoning::Applied::Untouched => None,
        };
        let (conns, all_cooling) = ordered_connections(state, &rt, &pdef.id, &cand.model);
        if conns.is_empty() {
            let msg = if all_cooling { format!("semua akun {} sedang cooldown", pdef.id) } else { format!("belum ada koneksi untuk provider {}", pdef.id) };
            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: if all_cooling { 429 } else { 503 }, error: Some(msg.clone()), ..Default::default() });
            last = Failure { status: if all_cooling { 429 } else { 503 }, message: msg };
            continue;
        }
        'conns: for conn in conns {
            let mut conn = match conn {
                Some(c) => Some(state.ensure_fresh(&c).await),
                None => None,
            };
            if pdef.id == crate::zed::PROVIDER {
                if let Some(c) = conn.as_mut() {
                    match crate::zed::llm_token(state, c, false).await {
                        Ok(token) => c.llm_token = Some(token),
                        Err(e) => {
                            attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), connection_id: Some(c.id), status: 502, error: Some(e.clone()), ..Default::default() });
                            last = Failure { status: 502, message: e };
                            continue 'conns;
                        }
                    }
                }
            }
            let built = if systemone {
                crate::systemone::url(&pdef.id, conn.as_ref(), &cand.model).map(|url| executor::Target { url, headers: executor::headers_for(&pdef, conn.as_ref(), &Format::Openai, false), body: crate::systemone::body(&body_up, &cand.model) })
            } else if pdef.id == crate::zed::PROVIDER {
                let openai_body = match translate::request_to_openai(client_fmt, body_up.clone()) {
                    Ok(b) => b,
                    Err(e) => {
                        attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), status: 501, error: Some(e.to_string()), ..Default::default() });
                        last = Failure { status: 501, message: e.to_string() };
                        break 'conns;
                    }
                };
                executor::build(&pdef, conn.as_ref(), &cand.model, openai_body, true, &executor::ClientHints::default())
            } else {
                {
                    let beta = ctx.headers_json.get("anthropic-beta").and_then(|v| v.as_str()).unwrap_or("");
                    let hints = executor::ClientHints { user_agent: ctx.user_agent.as_deref().unwrap_or(""), anthropic_beta: beta };
                    executor::build(&pdef, conn.as_ref(), &cand.model, body_up.clone(), stream, &hints)
                }
            };
            let target = match built {
                Ok(mut t) => {
                    if reasoning_sent.as_deref().is_some_and(|l| l != "unsupported") {
                        if let Some(actual) = keiko_core::reasoning::requested(&up_fmt, &t.body) {
                            reasoning_sent = Some(actual);
                        }
                    }
                    if let Some(p) = ctx.passthrough_path.as_ref().filter(|_| !systemone) {
                        let base = conn.as_ref().and_then(|c| c.base_url_override.clone()).or_else(|| pdef.base_url.clone()).unwrap_or_default();
                        t.url = executor::sibling_url(&base, p);
                        if let Some(o) = t.body.as_object_mut() {
                            o.remove("stream_options");
                        }
                    }
                    t
                }
                Err(e) => {
                    attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), connection_id: conn.as_ref().map(|c| c.id), status: 501, error: Some(e.clone()), ..Default::default() });
                    last = Failure { status: 501, message: e };
                    break 'conns;
                }
            };
            let client = state.client_for(conn.as_ref().and_then(|c| c.proxy_url.as_deref()));
            let sent = Instant::now();
            let span = tracing::info_span!(parent: &ctx.span, "upstream", otel.name = %format!("POST {}", pdef.id), gen_ai.system = %pdef.id, gen_ai.request.model = %cand.model, http.response.status_code = tracing::field::Empty, nr.connection_id = tracing::field::Empty);
            if let Some(c) = &conn {
                span.record("nr.connection_id", tracing::field::display(c.id));
            }
            let res = client.post(&target.url).headers(target.headers.clone()).json(&target.body).send().instrument(span.clone()).await;
            match res {
                Ok(resp) if resp.status().is_success() => {
                    span.record("http.response.status_code", resp.status().as_u16());
                    if let Some(c) = &conn {
                        state.clear_cooldown(&c.id);
                    }
                    attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), connection_id: conn.as_ref().map(|c| c.id), status: resp.status().as_u16(), latency_ms: sent.elapsed().as_millis() as u64, ..Default::default() });
                    let event_format = if pdef.id == crate::zed::PROVIDER { conn.as_ref().map(|c| crate::zed::wire_for(c, &cand.model).format()) } else { None };
                    return Ok(Success { cand: cand.clone(), conn_id: conn.as_ref().map(|c| c.id), upstream_format: up_fmt.clone(), event_format, resp, sent_at: sent, reasoning: reasoning_sent.clone() });
                }
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    span.record("http.response.status_code", status);
                    let text = tokio::time::timeout(Duration::from_secs(30), resp.text()).await.ok().and_then(|r| r.ok()).unwrap_or_default();
                    let d = classify(&pdef.id, status, &text);
                    let cd = conn.as_ref().and_then(|c| state.apply_cooldown(&c.id, &cand.model, &d, status));
                    let (msg, _) = truncate(&text, 2000);
                    attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), connection_id: conn.as_ref().map(|c| c.id), status, error: Some(msg.clone()), latency_ms: sent.elapsed().as_millis() as u64, cooldown_ms: cd });
                    tracing::warn!(provider = %pdef.id, model = %cand.model, status, "upstream gagal");
                    last = Failure { status, message: extract_error_message(&msg).unwrap_or(msg) };
                    if d.action == Action::RequestScoped {
                        break 'conns;
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    let d = classify(&pdef.id, 0, &msg);
                    let cd = conn.as_ref().and_then(|c| state.apply_cooldown(&c.id, &cand.model, &d, 0));
                    attempts.push(Attempt { provider: cand.provider.clone(), model: cand.model.clone(), connection_id: conn.as_ref().map(|c| c.id), status: 502, error: Some(msg.clone()), latency_ms: sent.elapsed().as_millis() as u64, cooldown_ms: cd });
                    last = Failure { status: if e.is_timeout() { 504 } else { 502 }, message: msg };
                }
            }
        }
    }
    Err(last)
}

fn extract_error_message(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v.pointer("/error/message").or_else(|| v.get("message")).or_else(|| v.get("error")).and_then(|m| m.as_str()).map(|s| s.to_string())
}

/// Catat hasil akhir: biaya, budget, metrik, span dan log.
#[allow(clippy::too_many_arguments)]
pub async fn finalize(state: &AppState, ctx: &ReqCtx, mut log: LogRecord, budgets: &[BudgetState], cand: Option<&Candidate>, usage: Usage, extra_cost: i64, status: u16, response_text: Option<String>, error: Option<String>, ttft_ms: Option<i64>, upstream_ms: Option<i64>) {
    let rt = state.rt();
    let cost = cand.map(|c| rt.pricing.cost_micros(&c.provider, &c.model, &usage)).unwrap_or(0) + extra_cost;
    if let (Some(c), true) = (cand, cost > 0) {
        match budget::record(&state.db, budgets, &c.provider, &c.model, cost - extra_cost).await {
            Ok(crossed) => {
                for b in crossed {
                    crate::alerts::budget_alert(state, &b, cost);
                }
            }
            Err(e) => tracing::error!(error = %e, "gagal mencatat budget"),
        }
    }
    if let Some(k) = &ctx.key {
        state.add_rate_tokens(k.id, usage.total());
    }
    let latency = ctx.start.elapsed();
    let (prov, model) = cand.map(|c| (c.provider.clone(), c.model.clone())).unwrap_or_default();
    let labels = [("provider", prov.clone()), ("model", model.clone()), ("status", status.to_string()), ("endpoint", ctx.endpoint.clone())];
    metrics::counter!("keiko_requests_total", &labels).increment(1);
    metrics::histogram!("keiko_request_duration_seconds", &labels[..2]).record(latency.as_secs_f64());
    if let Some(t) = ttft_ms {
        metrics::histogram!("keiko_time_to_first_token_seconds", &labels[..2]).record(t as f64 / 1000.0);
    }
    for (ty, n) in [("input", usage.input_tokens), ("output", usage.output_tokens), ("cache_read", usage.cache_read_tokens), ("cache_write", usage.cache_write_tokens), ("reasoning", usage.reasoning_tokens)] {
        if n > 0 {
            metrics::counter!("keiko_tokens_total", "provider" => prov.clone(), "model" => model.clone(), "type" => ty).increment(n as u64);
        }
    }
    if cost > 0 {
        metrics::counter!("keiko_cost_micros_total", "provider" => prov.clone(), "model" => model.clone()).increment(cost as u64);
    }
    if status < 400 && cand.is_some() {
        state.record_latency(&format!("{prov}/{model}"), latency.as_millis() as f64);
    }
    ctx.span.record("gen_ai.response.model", tracing::field::display(&model));
    ctx.span.record("gen_ai.system", tracing::field::display(&prov));
    ctx.span.record("gen_ai.usage.input_tokens", usage.input_tokens);
    ctx.span.record("gen_ai.usage.output_tokens", usage.output_tokens);
    ctx.span.record("gen_ai.usage.cache_read_tokens", usage.cache_read_tokens);
    ctx.span.record("gen_ai.usage.cache_write_tokens", usage.cache_write_tokens);
    ctx.span.record("nr.cost_usd", cost as f64 / 1e6);
    ctx.span.record("http.response.status_code", status);
    if let Some(c) = cand {
        log.provider = Some(c.provider.clone());
        log.model = Some(c.model.clone());
    }
    log.status_code = status as i32;
    log.error = error;
    log.input_tokens = usage.input_tokens;
    log.output_tokens = usage.output_tokens;
    log.cache_read_tokens = usage.cache_read_tokens;
    log.cache_write_tokens = usage.cache_write_tokens;
    log.reasoning_tokens = usage.reasoning_tokens;
    log.cost_micros = cost;
    log.latency_ms = latency.as_millis() as i64;
    log.ttft_ms = ttft_ms;
    log.upstream_latency_ms = upstream_ms;
    if rt.settings.log_response_bodies {
        if let Some(t) = response_text {
            let (s, tr) = truncate(&t, rt.settings.log_max_body_bytes);
            log.response_body = Some(s);
            log.response_truncated = tr;
        }
    }
    state.logs.send(log);
}

fn apply_savers(state: &AppState, ctx: &ReqCtx, body: &mut Value) {
    let rt = state.rt();
    if !ctx.token_saver {
        return;
    }
    if rt.settings.token_saver_rtk {
        let st = keiko_core::rtk::compress_body(body);
        if st.hits > 0 {
            metrics::counter!("keiko_token_saver_bytes_saved_total").increment((st.bytes_before - st.bytes_after) as u64);
        }
    }
    if rt.settings.caveman {
        match ctx.client_format {
            Format::Claude => {
                let prev = body.get("system").map(translate_text).unwrap_or_default();
                body["system"] = json!(if prev.is_empty() { CAVEMAN_PROMPT.to_string() } else { format!("{prev}\n\n{CAVEMAN_PROMPT}") });
            }
            Format::Openai | Format::Ollama => {
                if let Some(m) = body.get_mut("messages").and_then(|m| m.as_array_mut()) {
                    m.insert(0, json!({"role": "system", "content": CAVEMAN_PROMPT}));
                }
            }
            Format::OpenaiResponses => {
                let prev = body.get("instructions").and_then(|v| v.as_str()).unwrap_or("").to_string();
                body["instructions"] = json!(if prev.is_empty() { CAVEMAN_PROMPT.to_string() } else { format!("{prev}\n\n{CAVEMAN_PROMPT}") });
            }
            _ => {}
        }
    }
}

fn translate_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Entry point request chat untuk semua format klien.
pub async fn chat(state: AppState, ctx: ReqCtx, mut body: Value, model_override: Option<String>, stream: bool) -> Response {
    let requested = model_override.or_else(|| body.get("model").and_then(|m| m.as_str()).map(|s| s.to_string())).unwrap_or_default();
    let requested = keiko_core::model::strip_markers(&requested);
    if requested.is_empty() {
        return error_response(&ctx, 400, "field 'model' wajib diisi");
    }
    ctx.span.record("gen_ai.request.model", tracing::field::display(&requested));
    let mut log = base_log(&state, &ctx, &requested, stream);
    let budgets = match budget_ctx(&ctx) {
        Some(bc) => budget::applicable(&state.db, &bc).await.unwrap_or_default(),
        None => vec![],
    };
    if let Err(e) = budget::check_scope(&budgets) {
        let msg = e.message();
        finalize(&state, &ctx, log, &budgets, None, Usage::default(), 0, 402, None, Some(msg.clone()), None, None).await;
        return error_response(&ctx, 402, &msg);
    }
    if let Some(k) = &ctx.key {
        if let Err(l) = state.check_rate(k.id, k.rpm_limit, k.tpm_limit, estimate_tokens(&body)) {
            let msg = match l {
                crate::ratelimit::Limited::Rpm(n) => format!("rate limit key terlampaui: {n} request/menit"),
                crate::ratelimit::Limited::Tpm(n) => format!("rate limit key terlampaui: {n} token/menit"),
            };
            finalize(&state, &ctx, log, &budgets, None, Usage::default(), 0, 429, None, Some(msg.clone()), None, None).await;
            return error_response(&ctx, 429, &msg);
        }
    }
    let extra: Vec<String> = body.get("models").and_then(|m| m.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
    if let Some(o) = body.as_object_mut() {
        o.remove("models");
    }
    let rt = state.rt();
    let (mut cands, combo_name, strategy, combo_cfg) = expand(&rt, &state, &requested, &extra);
    log.combo = combo_name.clone();
    if cands.is_empty() {
        let msg = format!("combo '{}' tidak punya anggota", combo_name.unwrap_or_default());
        finalize(&state, &ctx, log, &budgets, None, Usage::default(), 0, 404, None, Some(msg.clone()), None, None).await;
        return error_response(&ctx, 404, &msg);
    }
    apply_savers(&state, &ctx, &mut body);
    let mut extra_cost = 0i64;
    let mut attempts = Vec::new();
    if strategy == Strategy::Fusion {
        return crate::fusion::fusion(state.clone(), ctx, log, budgets, requested, cands, combo_cfg, body, stream).await;
    }
    if strategy == Strategy::Smart && cands.len() > 1 {
        if let Some((idx, cost)) = crate::fusion::smart_pick(&state, &ctx, &cands, &combo_cfg, &body, &budgets).await {
            extra_cost += cost;
            if idx < cands.len() {
                let c = cands.remove(idx);
                cands.insert(0, c);
            }
        }
    }
    let client_fmt = ctx.client_format.clone();
    let res = attempt_all(&state, &ctx, &requested, &cands, &client_fmt, &body, stream, &budgets, &mut attempts).await;
    log.attempts = attempts;
    match res {
        Err(f) => {
            let msg = f.message.clone();
            finalize(&state, &ctx, log, &budgets, None, Usage::default(), extra_cost, f.status, None, Some(msg.clone()), None, None).await;
            error_response(&ctx, f.status, &msg)
        }
        Ok(s) => {
            log.connection_id = s.conn_id;
            if stream {
                stream_response(state, ctx, log, budgets, s, extra_cost).await
            } else {
                nonstream_response(state, ctx, log, budgets, s, extra_cost).await
            }
        }
    }
}

async fn nonstream_response(state: AppState, ctx: ReqCtx, log: LogRecord, budgets: Vec<BudgetState>, s: Success, extra_cost: i64) -> Response {
    let upstream_ms = s.sent_at.elapsed().as_millis() as i64;
    let bytes = match s.resp.bytes().await {
        Ok(b) => b,
        Err(e) => {
            let msg = format!("gagal membaca respons upstream: {e}");
            finalize(&state, &ctx, log, &budgets, Some(&s.cand), Usage::default(), extra_cost, 502, None, Some(msg.clone()), None, Some(upstream_ms)).await;
            return error_response(&ctx, 502, &msg);
        }
    };
    let upstream_ms = s.sent_at.elapsed().as_millis() as i64;
    let raw = String::from_utf8_lossy(&bytes).to_string();
    let zed_envelope = s.event_format.clone();
    let parsed = match &zed_envelope {
        Some(ev_fmt) => crate::zed::collect(ev_fmt, &s.cand.model, &bytes),
        None => executor::parse_body(&bytes),
    };
    let v = match parsed {
        Ok(v) => v,
        Err(msg) => {
            finalize(&state, &ctx, log, &budgets, Some(&s.cand), Usage::default(), extra_cost, 502, Some(raw), Some(msg.clone()), None, Some(upstream_ms)).await;
            return error_response(&ctx, 502, &msg);
        }
    };
    let up_eff = if zed_envelope.is_some() {
        Format::Openai
    } else if s.upstream_format == Format::Ollama {
        Format::Openai
    } else {
        s.upstream_format.clone()
    };
    let usage = translate::usage_from_response(&up_eff, &v);
    let out = translate::translate_response(&up_eff, &ctx.client_format, v);
    finalize(&state, &ctx, log, &budgets, Some(&s.cand), usage, extra_cost, 200, Some(raw), None, Some(upstream_ms), Some(upstream_ms)).await;
    let mut r = axum::Json(out).into_response();
    decorate(&mut r, &ctx, &s.cand, s.reasoning.as_deref());
    r
}

/// Header trace, provider dan model yang menjawab.
/// Response headers that say which provider, model and reasoning level served the request.
/// `x-keiko-reasoning-effort` is `unsupported` when the model does not reason and the
/// requested level was dropped.
pub fn decorate(r: &mut Response, ctx: &ReqCtx, c: &Candidate, reasoning: Option<&str>) {
    let h = r.headers_mut();
    let mut pairs = vec![("x-keiko-trace-id", ctx.trace_id.clone()), ("x-keiko-provider", c.provider.clone()), ("x-keiko-model", c.model.clone())];
    if let Some(level) = reasoning {
        pairs.push(("x-keiko-reasoning-effort", level.to_string()));
    }
    for (k, v) in pairs {
        if let Ok(val) = HeaderValue::from_str(&v) {
            h.insert(k, val);
        }
    }
}

async fn stream_response(state: AppState, ctx: ReqCtx, log: LogRecord, budgets: Vec<BudgetState>, s: Success, extra_cost: i64) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    let client_fmt = ctx.client_format.clone();
    let up_eff = if s.upstream_format == Format::Ollama { Format::Openai } else { s.upstream_format.clone() };
    let passthrough = up_eff == client_fmt;
    let zed_envelope = s.event_format.clone();
    let cand = s.cand.clone();
    let max_capture = state.rt().settings.log_max_body_bytes;
    let ctx2 = ctx.clone();
    tokio::spawn(async move {
        let sent_at = s.sent_at;
        let mut up = s.resp.bytes_stream();
        let mut parser = SseParser::default();
        let mut decoder = StreamDecoder::new(&up_eff, &cand.model);
        let mut zed_stream = zed_envelope.as_ref().map(|f| crate::zed::Stream::new(f, &cand.model));
        let mut encoder = StreamEncoder::new(&client_fmt, &cand.model);
        let mut captured: Vec<u8> = Vec::new();
        let mut truncated = false;
        let mut ttft: Option<i64> = None;
        let mut error: Option<String> = None;
        let mut client_gone = false;
        while let Some(item) = up.next().await {
            match item {
                Ok(b) => {
                    if ttft.is_none() {
                        ttft = Some(ctx2.start.elapsed().as_millis() as i64);
                    }
                    if captured.len() < max_capture {
                        let take = (max_capture - captured.len()).min(b.len());
                        captured.extend_from_slice(&b[..take]);
                        truncated |= take < b.len();
                    } else {
                        truncated = true;
                    }
                    let out: Bytes = if let Some(z) = zed_stream.as_mut() {
                        let mut out = Vec::new();
                        for c in z.feed(&b) {
                            out.extend(encoder.on_chunk(&c));
                        }
                        Bytes::from(out)
                    } else if passthrough {
                        for ev in &parser.feed(&b) {
                            decoder.on_event(ev);
                        }
                        b
                    } else {
                        let mut out = Vec::new();
                        for ev in &parser.feed(&b) {
                            for c in decoder.on_event(ev) {
                                out.extend(encoder.on_chunk(&c));
                            }
                        }
                        Bytes::from(out)
                    };
                    if !out.is_empty() && tx.send(Ok(out)).await.is_err() {
                        client_gone = true;
                        break;
                    }
                }
                Err(e) => {
                    error = Some(format!("stream upstream terputus: {e}"));
                    break;
                }
            }
        }
        if !client_gone {
            let mut tail = Vec::new();
            if let Some(z) = zed_stream.as_mut() {
                for c in z.finish() {
                    tail.extend(encoder.on_chunk(&c));
                }
                if let Some(e) = z.error() {
                    error.get_or_insert_with(|| e.to_string());
                }
                tail.extend(encoder.finish(&z.usage()));
            } else {
                for ev in parser.finish() {
                    for c in decoder.on_event(&ev) {
                        if !passthrough {
                            tail.extend(encoder.on_chunk(&c));
                        }
                    }
                }
                if !passthrough {
                    tail.extend(encoder.finish(&decoder.usage()));
                }
            }
            if !tail.is_empty() {
                let _ = tx.send(Ok(Bytes::from(tail))).await;
            }
        }
        drop(tx);
        let usage = match zed_stream.as_ref() {
            Some(z) => z.usage(),
            None => decoder.usage(),
        };
        let status = if client_gone { 499 } else if error.is_some() { 502 } else { 200 };
        let mut log = log;
        if truncated {
            log.response_truncated = true;
        }
        let upstream_ms = Some(sent_at.elapsed().as_millis() as i64);
        finalize(&state, &ctx2, log, &budgets, Some(&cand), usage, extra_cost, status, Some(String::from_utf8_lossy(&captured).to_string()), error.or(if client_gone { Some("klien memutus koneksi".into()) } else { None }), ttft, upstream_ms).await;
    });
    let ct = if ctx.client_format == Format::Ollama { "application/x-ndjson" } else { "text/event-stream" };
    let mut r = Response::new(Body::from_stream(ReceiverStream::new(rx)));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
    decorate(&mut r, &ctx, &s.cand, s.reasoning.as_deref());
    r
}
