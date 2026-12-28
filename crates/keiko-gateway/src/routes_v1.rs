//! Route API kompatibel: OpenAI (`/v1/*`), Anthropic (`/v1/messages`), Gemini
//! (`/v1beta/*`), Ollama (`/api/chat`), plus passthrough embeddings, gambar dan TTS.

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, RawQuery, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::time::Instant;
use tracing::Instrument;

use keiko_core::translate::Format;
use keiko_core::usage::{estimate_tokens, Usage};

use crate::auth::{authenticate_key, extract_api_key};
use crate::logs::redact_headers;
use crate::pipeline::{self, attempt_all, error_response, expand, finalize, ReqCtx};
use crate::state::AppState;

fn client_ip(headers: &HeaderMap, peer: &SocketAddr) -> String {
    if peer.ip().is_loopback() {
        if let Some(f) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).and_then(|v| v.split(',').next()) {
            return f.trim().to_string();
        }
    }
    peer.ip().to_string()
}

fn new_span(endpoint: &str, op: &str) -> tracing::Span {
    tracing::info_span!(
        "gen_ai.request",
        otel.name = %format!("{op} {endpoint}"),
        otel.kind = "server",
        gen_ai.operation.name = %op,
        gen_ai.system = tracing::field::Empty,
        gen_ai.request.model = tracing::field::Empty,
        gen_ai.response.model = tracing::field::Empty,
        gen_ai.usage.input_tokens = tracing::field::Empty,
        gen_ai.usage.output_tokens = tracing::field::Empty,
        gen_ai.usage.cache_read_tokens = tracing::field::Empty,
        gen_ai.usage.cache_write_tokens = tracing::field::Empty,
        nr.cost_usd = tracing::field::Empty,
        nr.key_id = tracing::field::Empty,
        http.response.status_code = tracing::field::Empty,
    )
}

/// Konteks request tanpa autentikasi; pemanggil mengisi `key` atau `actor`.
pub fn base_ctx(headers: &HeaderMap, peer: &SocketAddr, endpoint: &str, fmt: Format, raw: Bytes, op: &str) -> ReqCtx {
    let span = new_span(endpoint, op);
    let trace_id = crate::telemetry::link_parent(&span, headers);
    ReqCtx {
        key: None,
        trace_id,
        endpoint: endpoint.to_string(),
        client_format: fmt,
        client_ip: Some(client_ip(headers, peer)),
        user_agent: headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(|s| s.to_string()),
        headers_json: redact_headers(headers),
        raw_body: raw,
        token_saver: headers.get("x-keiko-token-saver").and_then(|v| v.to_str().ok()).map(|v| !v.eq_ignore_ascii_case("off")).unwrap_or(true),
        start: Instant::now(),
        span,
        passthrough_path: None,
        actor: None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn make_ctx(state: &AppState, headers: &HeaderMap, peer: &SocketAddr, query: Option<&str>, endpoint: &str, fmt: Format, raw: Bytes, op: &str) -> Result<ReqCtx, Response> {
    let mut ctx = base_ctx(headers, peer, endpoint, fmt, raw, op);
    match authenticate_key(state, extract_api_key(headers, query)).await {
        Ok(k) => {
            if let Some(k) = &k {
                ctx.span.record("nr.key_id", tracing::field::display(k.id));
            }
            ctx.key = k;
            Ok(ctx)
        }
        Err(e) => {
            metrics::counter!("keiko_auth_failures_total").increment(1);
            Err(error_response(&ctx, 401, e.message()))
        }
    }
}

fn parse_json(ctx: &ReqCtx) -> Result<Value, Response> {
    serde_json::from_slice::<Value>(&ctx.raw_body).map_err(|e| error_response(ctx, 400, &format!("body JSON tidak valid: {e}")))
}

#[allow(clippy::too_many_arguments)]
async fn run_chat(state: AppState, headers: HeaderMap, peer: SocketAddr, query: Option<String>, endpoint: &str, fmt: Format, raw: Bytes, model_override: Option<String>, force_stream: Option<bool>) -> Response {
    let ctx = match make_ctx(&state, &headers, &peer, query.as_deref(), endpoint, fmt, raw, "chat").await {
        Ok(c) => c,
        Err(r) => return r,
    };
    chat_with(state, ctx, model_override, force_stream).await
}

/// Jalankan chat untuk konteks yang sudah diautentikasi.
pub async fn chat_with(state: AppState, ctx: ReqCtx, model_override: Option<String>, force_stream: Option<bool>) -> Response {
    let body = match parse_json(&ctx) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let stream = force_stream.unwrap_or_else(|| body.get("stream").and_then(|s| s.as_bool()).unwrap_or(ctx.client_format == Format::Ollama));
    let span = ctx.span.clone();
    pipeline::chat(state, ctx, body, model_override, stream).instrument(span).await
}

pub async fn chat_completions(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, RawQuery(q): RawQuery, headers: HeaderMap, raw: Bytes) -> Response {
    run_chat(s, headers, peer, q, "/v1/chat/completions", Format::Openai, raw, None, None).await
}

pub async fn messages(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, RawQuery(q): RawQuery, headers: HeaderMap, raw: Bytes) -> Response {
    run_chat(s, headers, peer, q, "/v1/messages", Format::Claude, raw, None, None).await
}

pub async fn responses(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, RawQuery(q): RawQuery, headers: HeaderMap, raw: Bytes) -> Response {
    run_chat(s, headers, peer, q, "/v1/responses", Format::OpenaiResponses, raw, None, None).await
}

pub async fn ollama_chat(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, RawQuery(q): RawQuery, headers: HeaderMap, raw: Bytes) -> Response {
    run_chat(s, headers, peer, q, "/api/chat", Format::Ollama, raw, None, None).await
}

/// `POST /v1beta/models/{model}:generateContent|streamGenerateContent`.
pub async fn gemini(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Path(rest): Path<String>, RawQuery(q): RawQuery, headers: HeaderMap, raw: Bytes) -> Response {
    let (model, action) = rest.rsplit_once(':').unwrap_or((rest.as_str(), "generateContent"));
    match action {
        "generateContent" => run_chat(s, headers, peer, q, "/v1beta/generateContent", Format::Gemini, raw, Some(model.to_string()), Some(false)).await,
        "streamGenerateContent" => run_chat(s, headers, peer, q, "/v1beta/streamGenerateContent", Format::Gemini, raw, Some(model.to_string()), Some(true)).await,
        "countTokens" => {
            let v: Value = serde_json::from_slice(&raw).unwrap_or(json!({}));
            Json(json!({"totalTokens": estimate_tokens(&v)})).into_response()
        }
        other => (StatusCode::NOT_FOUND, Json(json!({"error": {"code": 404, "message": format!("action {other} tidak didukung")}}))).into_response(),
    }
}

/// `POST /v1/messages/count_tokens` (estimasi ±4 karakter per token).
pub async fn count_tokens(State(s): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if let Err(e) = authenticate_key(&s, extract_api_key(&headers, None)).await {
        return (StatusCode::UNAUTHORIZED, Json(json!({"type": "error", "error": {"type": "authentication_error", "message": e.message()}}))).into_response();
    }
    let mut b = body.clone();
    if let Some(o) = b.as_object_mut() {
        o.remove("model");
    }
    Json(json!({"input_tokens": estimate_tokens(&b)})).into_response()
}

/// `true` bila nama model, alias atau combo masih menunjuk ke paling tidak satu provider aktif.
pub fn reaches_enabled_provider(rt: &crate::state::Runtime, name: &str) -> bool {
    use keiko_core::model::{resolve, Resolved};
    let combos = rt.combo_names();
    match resolve(name, &rt.catalog, &rt.aliases, &combos) {
        Resolved::Direct { provider, .. } => rt.provider_enabled(&provider),
        Resolved::Combo(c) => keiko_core::combo::flatten(&c, &rt.combo_members()).iter().any(|m| match resolve(m, &rt.catalog, &rt.aliases, &combos) {
            Resolved::Direct { provider, .. } => rt.provider_enabled(&provider),
            Resolved::Combo(_) => false,
        }),
    }
}

/// Daftar model yang bisa dipakai (koneksi aktif + combo + alias + model kustom).
/// Provider yang dimatikan admin tidak ikut, begitu juga combo dan alias yang hanya
/// menunjuk ke provider itu.
pub fn model_ids(state: &AppState, key: Option<&crate::auth::VirtualKey>) -> Vec<(String, String)> {
    let rt = state.rt();
    let mut out: Vec<(String, String)> = Vec::new();
    for c in rt.combos.keys().filter(|c| reaches_enabled_provider(&rt, c)) {
        out.push((c.clone(), "combo".into()));
    }
    for a in rt.aliases.keys().filter(|a| reaches_enabled_provider(&rt, a)) {
        out.push((a.clone(), "alias".into()));
    }
    let all = rt.settings.model_list_mode == "all";
    for p in rt.catalog.providers() {
        let connected = rt.connections.contains_key(&p.id) || p.auth_type == "none" && p.custom;
        if !(connected || all) || !p.is_supported() || !rt.provider_enabled(&p.id) {
            continue;
        }
        let prefix = p.alias.clone().unwrap_or_else(|| p.id.clone());
        for m in p.models.iter().filter(|m| m.kind == "llm" || m.kind.is_empty() || m.kind == "embedding") {
            if rt.disabled.contains(&(p.id.clone(), m.id.clone())) {
                continue;
            }
            out.push((format!("{prefix}/{}", m.id), p.id.clone()));
        }
    }
    if let Some(k) = key {
        out.retain(|(id, owner)| k.allows_model(id, Some(owner), id.split_once('/').map(|x| x.1)));
    }
    out
}

/// One `/v1/models` entry. Besides the OpenAI fields it carries what a harness needs to
/// pick settings: the input limit (`max_input_tokens`, also given as `context_window`),
/// the output limit, input and output modalities, and the reasoning levels the provider
/// accepts. `limits_from_maker` lists the fields that are the model maker's figures
/// rather than the serving provider's. Fields no source has are left out.
pub fn model_card(rt: &crate::state::Runtime, id: &str, owner: &str) -> Value {
    use keiko_core::model::{resolve, Resolved};
    let mut card = json!({"id": id, "object": "model", "created": 0, "owned_by": owner});
    let Resolved::Direct { provider, model } = resolve(id, &rt.catalog, &rt.aliases, &rt.combo_names()) else { return card };
    let listed = id.split_once('/').map(|(_, m)| m).unwrap_or(id);
    let def = rt.catalog.get(&provider).and_then(|p| p.models.iter().find(|m| m.id == listed).or_else(|| p.models.iter().find(|m| m.id == model)));
    let meta = def.and_then(|m| m.meta.clone()).or_else(|| rt.catalog.model_meta(&provider, &model));
    if let Some(ctx) = def.and_then(|m| m.context()).or_else(|| meta.as_ref().and_then(|m| m.context)) {
        card["max_input_tokens"] = json!(ctx);
        card["context_window"] = json!(ctx);
    }
    let Some(meta) = meta else { return card };
    if !meta.maker.is_empty() {
        card["limits_from_maker"] = json!(meta.maker);
    }
    if let Some(v) = meta.max_output {
        card["max_output_tokens"] = json!(v);
    }
    if !meta.input.is_empty() {
        card["input_modalities"] = json!(meta.input);
    }
    if !meta.output.is_empty() {
        card["output_modalities"] = json!(meta.output);
    }
    card["reasoning"] = match &meta.reasoning {
        Some(r) => json!({"supported": true, "levels": r.levels, "default": r.default, "fixed": r.fixed, "can_disable": r.levels.iter().any(|l| l == "none")}),
        None => json!({"supported": false}),
    };
    card
}

pub async fn list_models(State(s): State<AppState>, RawQuery(q): RawQuery, headers: HeaderMap) -> Response {
    let key = match authenticate_key(&s, extract_api_key(&headers, q.as_deref())).await {
        Ok(k) => k,
        Err(e) => return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": e.message()}}))).into_response(),
    };
    let rt = s.rt();
    let data: Vec<Value> = model_ids(&s, key.as_deref()).into_iter().map(|(id, owner)| model_card(&rt, &id, &owner)).collect();
    Json(json!({"object": "list", "data": data})).into_response()
}

pub async fn get_model(State(s): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let key = match authenticate_key(&s, extract_api_key(&headers, None)).await {
        Ok(k) => k,
        Err(e) => return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": e.message()}}))).into_response(),
    };
    match model_ids(&s, key.as_deref()).into_iter().find(|(m, _)| *m == id) {
        Some((id, owner)) => Json(model_card(&s.rt(), &id, &owner)).into_response(),
        None => (StatusCode::NOT_FOUND, Json(keiko_core::errors::openai_error(404, "model tidak ditemukan"))).into_response(),
    }
}

pub async fn gemini_models(State(s): State<AppState>, RawQuery(q): RawQuery, headers: HeaderMap) -> Response {
    let key = match authenticate_key(&s, extract_api_key(&headers, q.as_deref())).await {
        Ok(k) => k,
        Err(e) => return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"code": 401, "message": e.message()}}))).into_response(),
    };
    let models: Vec<Value> = model_ids(&s, key.as_deref()).into_iter().map(|(id, _)| json!({"name": format!("models/{id}"), "displayName": id, "supportedGenerationMethods": ["generateContent", "streamGenerateContent"]})).collect();
    Json(json!({"models": models})).into_response()
}

pub async fn ollama_tags(State(s): State<AppState>, headers: HeaderMap) -> Response {
    let key = authenticate_key(&s, extract_api_key(&headers, None)).await.ok().flatten();
    let models: Vec<Value> = model_ids(&s, key.as_deref()).into_iter().map(|(id, _)| json!({"name": id, "model": id, "modified_at": "1970-01-01T00:00:00Z", "size": 0, "digest": "", "details": {"format": "remote"}})).collect();
    Json(json!({"models": models})).into_response()
}

async fn passthrough(state: AppState, headers: HeaderMap, peer: SocketAddr, endpoint: &str, path: &str, raw: Bytes) -> Response {
    let ctx = match make_ctx(&state, &headers, &peer, None, endpoint, Format::Openai, raw, path.split('/').next().unwrap_or("call")).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    passthrough_with(state, ctx, path).await
}

/// Teruskan endpoint OpenAI non-chat (`path` relatif terhadap base URL provider).
pub async fn passthrough_with(state: AppState, mut ctx: ReqCtx, path: &str) -> Response {
    ctx.passthrough_path = Some(path.to_string());
    let body = match parse_json(&ctx) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let requested = body.get("model").and_then(|m| m.as_str()).unwrap_or("").to_string();
    if requested.is_empty() {
        return error_response(&ctx, 400, "field 'model' wajib diisi");
    }
    if path == crate::systemone::PATH {
        if let Err(e) = crate::systemone::validate(&body) {
            return error_response(&ctx, 400, e);
        }
    }
    let span = ctx.span.clone();
    async move {
        let mut log = LogStart::new(&state, &ctx, &requested);
        let budgets = match pipeline::budget_ctx(&ctx) {
            Some(bc) => crate::budget::applicable(&state.db, &bc).await.unwrap_or_default(),
            None => vec![],
        };
        if let Err(e) = crate::budget::check_scope(&budgets) {
            return error_response(&ctx, 402, &e.message());
        }
        if let Some(k) = &ctx.key {
            if state.check_rate(k.id, k.rpm_limit, k.tpm_limit, estimate_tokens(&body)).is_err() {
                return error_response(&ctx, 429, "rate limit key terlampaui");
            }
        }
        let rt = state.rt();
        let (cands, combo, _, _) = expand(&rt, &state, &requested, &[]);
        log.0.combo = combo;
        let mut attempts = vec![];
        let res = attempt_all(&state, &ctx, &requested, &cands, &Format::Openai, &body, false, &budgets, &mut attempts).await;
        log.0.attempts = attempts;
        match res {
            Err(f) => {
                finalize(&state, &ctx, log.0, &budgets, None, Usage::default(), 0, f.status, None, Some(f.message.clone()), None, None).await;
                error_response(&ctx, f.status, &f.message)
            }
            Ok(s) => {
                log.0.connection_id = s.conn_id;
                let ct = s.resp.headers().get(header::CONTENT_TYPE).cloned().unwrap_or(HeaderValue::from_static("application/json"));
                let bytes = s.resp.bytes().await.unwrap_or_default();
                let ms = s.sent_at.elapsed().as_millis() as i64;
                let is_json = ct.to_str().map(|c| c.contains("json")).unwrap_or(false);
                let bytes = if is_json && path == crate::systemone::PATH {
                    serde_json::from_slice::<Value>(&bytes).ok().map(|v| Bytes::from(crate::systemone::unwrap(v).to_string())).unwrap_or(bytes)
                } else {
                    bytes
                };
                let (usage, text) = if is_json {
                    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                    let u = v.get("usage").unwrap_or(&Value::Null);
                    let usage = if u.get("input_tokens").is_some() { Usage::from_claude(u) } else { Usage::from_openai(u) };
                    (usage, Some(String::from_utf8_lossy(&bytes).to_string()))
                } else {
                    (Usage { input_tokens: estimate_tokens(&body), ..Default::default() }, Some(format!("[{} bytes {}]", bytes.len(), ct.to_str().unwrap_or(""))))
                };
                finalize(&state, &ctx, log.0, &budgets, Some(&s.cand), usage, 0, 200, text, None, None, Some(ms)).await;
                let mut r = Response::new(axum::body::Body::from(bytes));
                r.headers_mut().insert(header::CONTENT_TYPE, ct);
                pipeline::decorate(&mut r, &ctx, &s.cand, s.reasoning.as_deref());
                r
            }
        }
    }
    .instrument(span)
    .await
}

struct LogStart(crate::logs::LogRecord);

impl LogStart {
    fn new(state: &AppState, ctx: &ReqCtx, requested: &str) -> LogStart {
        let rt = state.rt();
        let body = if rt.settings.log_request_bodies { serde_json::from_slice(&ctx.raw_body).ok() } else { None };
        LogStart(crate::logs::LogRecord {
            id: uuid::Uuid::new_v4(),
            trace_id: Some(ctx.trace_id.clone()),
            org_id: ctx.key.as_ref().map(|k| k.org_id).or(ctx.actor.map(|a| a.org_id)),
            key_id: ctx.key.as_ref().map(|k| k.id),
            user_id: ctx.key.as_ref().and_then(|k| k.owner_user_id).or(ctx.actor.map(|a| a.user_id)),
            team_id: ctx.key.as_ref().and_then(|k| k.team_id),
            project_id: ctx.key.as_ref().and_then(|k| k.project_id),
            endpoint: ctx.endpoint.clone(),
            client_format: "openai".into(),
            requested_model: Some(requested.to_string()),
            request_headers: ctx.headers_json.clone(),
            request_body: body,
            client_ip: ctx.client_ip.clone(),
            user_agent: ctx.user_agent.clone(),
            ..Default::default()
        })
    }
}

pub async fn embeddings(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    passthrough(s, headers, peer, "/v1/embeddings", "embeddings", raw).await
}

pub async fn images(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    passthrough(s, headers, peer, "/v1/images/generations", "images/generations", raw).await
}

pub async fn speech(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    passthrough(s, headers, peer, "/v1/audio/speech", "audio/speech", raw).await
}

/// `POST /v1/systemone`: model keputusan System One, body diteruskan apa adanya.
pub async fn systemone(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    passthrough(s, headers, peer, "/v1/systemone", crate::systemone::PATH, raw).await
}

pub async fn moderations(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    passthrough(s, headers, peer, "/v1/moderations", "moderations", raw).await
}
