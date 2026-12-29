//! Tes integrasi end-to-end: gateway sungguhan + Postgres + upstream tiruan.
//!
//! Butuh Postgres. Atur `TEST_DATABASE_URL` ke database admin (default
//! `postgres://postgres@127.0.0.1:5433/postgres`); tiap tes membuat database sendiri.

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Form, Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use keiko_gateway::config::Config;

#[derive(Clone, Default)]
struct Mock {
    bodies: Arc<Mutex<Vec<(String, Value)>>>,
    headers: Arc<Mutex<Vec<HeaderMap>>>,
    urls: Arc<Mutex<Vec<String>>>,
    /// HTTP status the usage endpoints answer with; 0 means a normal answer.
    usage_status: Arc<Mutex<u16>>,
}

fn bearer(h: &HeaderMap) -> String {
    h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").trim_start_matches("Bearer ").to_string()
}

async fn mock_openai(State(m): State<Mock>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    let key = bearer(&h);
    m.bodies.lock().unwrap().push((key.clone(), b.clone()));
    match key.as_str() {
        "bad" => return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": "invalid api key"}}))).into_response(),
        "rl" => return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": {"message": "Rate limit reached for requests"}}))).into_response(),
        "ctx" => return (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": "maximum context length exceeded"}}))).into_response(),
        _ => {}
    }
    let usage = json!({"prompt_tokens": 50, "completion_tokens": 20, "total_tokens": 70, "prompt_tokens_details": {"cached_tokens": 30}});
    if b.get("stream").and_then(|s| s.as_bool()).unwrap_or(false) {
        let mut s = String::new();
        for (i, t) in ["Halo", " dunia"].iter().enumerate() {
            let role = if i == 0 { json!({"role": "assistant", "content": t}) } else { json!({"content": t}) };
            s.push_str(&format!("data: {}\n\n", json!({"id": "c1", "object": "chat.completion.chunk", "model": b["model"], "choices": [{"index": 0, "delta": role, "finish_reason": null}]})));
        }
        s.push_str(&format!("data: {}\n\n", json!({"id": "c1", "object": "chat.completion.chunk", "model": b["model"], "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})));
        s.push_str(&format!("data: {}\n\n", json!({"id": "c1", "object": "chat.completion.chunk", "model": b["model"], "choices": [], "usage": usage})));
        s.push_str("data: [DONE]\n\n");
        return Response::builder().header("content-type", "text/event-stream").body(Body::from(s)).unwrap();
    }
    Json(json!({"id": "c1", "object": "chat.completion", "model": b["model"], "choices": [{"index": 0, "message": {"role": "assistant", "content": "Halo dunia"}, "finish_reason": "stop"}], "usage": usage})).into_response()
}

async fn mock_claude(State(m): State<Mock>, h: HeaderMap, uri: axum::http::Uri, Json(b): Json<Value>) -> Response {
    m.headers.lock().unwrap().push(h.clone());
    m.urls.lock().unwrap().push(uri.to_string());
    let xkey = h.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let key = if xkey.is_empty() { bearer(&h) } else { xkey };
    m.bodies.lock().unwrap().push((key, b.clone()));
    let usage = json!({"input_tokens": 10, "output_tokens": 7, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 20});
    if b.get("stream").and_then(|s| s.as_bool()).unwrap_or(false) {
        let evs = [
            ("message_start", json!({"type": "message_start", "message": {"id": "msg_1", "model": b["model"], "usage": {"input_tokens": 10, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 20, "output_tokens": 1}}})),
            ("content_block_start", json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})),
            ("content_block_delta", json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hai"}})),
            ("content_block_stop", json!({"type": "content_block_stop", "index": 0})),
            ("message_delta", json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 7}})),
            ("message_stop", json!({"type": "message_stop"})),
        ];
        let s: String = evs.iter().map(|(e, d)| format!("event: {e}\ndata: {d}\n\n")).collect();
        return Response::builder().header("content-type", "text/event-stream").body(Body::from(s)).unwrap();
    }
    Json(json!({"id": "msg_1", "type": "message", "role": "assistant", "model": b["model"], "content": [{"type": "text", "text": "Hai"}], "stop_reason": "end_turn", "usage": usage})).into_response()
}

async fn mock_embeddings(Json(b): Json<Value>) -> Response {
    Json(json!({"object": "list", "model": b["model"], "data": [{"object": "embedding", "index": 0, "embedding": [0.1, 0.2]}], "usage": {"prompt_tokens": 4, "total_tokens": 4}})).into_response()
}

async fn mock_mcp(Json(b): Json<Value>) -> Response {
    let id = b.get("id").cloned();
    let method = b["method"].as_str().unwrap_or("");
    let Some(id) = id else { return StatusCode::ACCEPTED.into_response() };
    let result = match method {
        "initialize" => json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "mock", "version": "1"}}),
        "tools/list" => json!({"tools": [{"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}, {"name": "danger", "description": "Danger", "inputSchema": {"type": "object"}}]}),
        "tools/call" => json!({"content": [{"type": "text", "text": format!("echo:{}", b["params"]["arguments"]["text"].as_str().unwrap_or(""))}]}),
        _ => json!({}),
    };
    let mut r = Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response();
    r.headers_mut().insert("mcp-session-id", "sess-1".parse().unwrap());
    r
}

/// Token OAuth Anthropic tiruan: JSON, refresh token sekali pakai.
async fn mock_anthropic_token(State(m): State<Mock>, Json(b): Json<Value>) -> Response {
    let get = |k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    m.bodies.lock().unwrap().push((format!("claude-token:{}", get("grant_type")), b.clone()));
    let grant = if get("grant_type") == "refresh_token" { get("refresh_token") } else { get("code") };
    let (expires, n) = match grant.as_str() {
        "ac_ok" => (3600, 1),
        "ac_hampir_habis" => (1, 1),
        "refresh-1" => {
            tokio::time::sleep(Duration::from_millis(150)).await;
            (3600, 2)
        }
        _ => return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant"}))).into_response(),
    };
    Json(json!({"access_token": format!("sk-ant-oat01-access-{n}"), "refresh_token": format!("refresh-{n}"), "expires_in": expires, "account": {"email_address": "saya@contoh.id"}})).into_response()
}

/// Token OAuth tiruan. Tiap refresh token hanya berlaku sekali, seperti di OpenAI.
async fn mock_openai_token(State(m): State<Mock>, Form(f): Form<HashMap<String, String>>) -> Response {
    let get = |k: &str| f.get(k).cloned().unwrap_or_default();
    m.bodies.lock().unwrap().push((format!("token:{}", get("grant_type")), json!(f)));
    let grant = if get("grant_type") == "refresh_token" { get("refresh_token") } else { get("code") };
    let (expires, n) = match grant.as_str() {
        "ac_ok" => (3600, 1),
        "ac_hampir_habis" => (1, 1),
        "refresh-1" => {
            tokio::time::sleep(Duration::from_millis(150)).await;
            (3600, 2)
        }
        _ => return (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": "invalid_grant"}}))).into_response(),
    };
    let claims = json!({"email": "saya@contoh.id", "https://api.openai.com/auth": {"chatgpt_account_id": "acc-123"}});
    let id_token = format!("e30.{}.x", base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, claims.to_string()));
    Json(json!({"access_token": format!("access-{n}"), "refresh_token": format!("refresh-{n}"), "id_token": id_token, "expires_in": expires})).into_response()
}

/// ChatGPT's usage endpoint, made up: two windows with their lengths and a code review limit.
async fn mock_chatgpt_usage(State(m): State<Mock>, h: HeaderMap) -> Response {
    m.bodies.lock().unwrap().push(("usage:chatgpt".into(), json!({"token": bearer(&h), "account": h.get("chatgpt-account-id").and_then(|v| v.to_str().ok())})));
    let status = *m.usage_status.lock().unwrap();
    if status != 0 {
        return (StatusCode::from_u16(status).unwrap(), Json(json!({"error": "made-up failure"}))).into_response();
    }
    Json(json!({
        "plan_type": "plus",
        "rate_limit": {"limit_reached": false, "primary_window": {"used_percent": 42, "limit_window_seconds": 18000, "reset_after_seconds": 3600}, "secondary_window": {"used_percent": 12, "limit_window_seconds": 604800, "reset_after_seconds": 400000}},
        "code_review_rate_limit": {"primary_window": {"used_percent": 3, "limit_window_seconds": 604800, "reset_after_seconds": 500000}},
        "rate_limit_reset_credits": {"available_count": 1}
    })).into_response()
}

/// Claude's OAuth usage endpoint, made up.
async fn mock_claude_usage(State(m): State<Mock>, h: HeaderMap) -> Response {
    m.bodies.lock().unwrap().push(("usage:claude".into(), json!({"token": bearer(&h), "beta": h.get("anthropic-beta").and_then(|v| v.to_str().ok())})));
    let status = *m.usage_status.lock().unwrap();
    if status != 0 {
        return (StatusCode::from_u16(status).unwrap(), Json(json!({"error": "made-up failure"}))).into_response();
    }
    Json(json!({"five_hour": {"utilization": 64.0, "resets_at": "2030-01-01T05:00:00Z"}, "seven_day": {"utilization": 21.0, "resets_at": "2030-01-05T00:00:00Z"}, "seven_day_opus": {"utilization": 80.0, "resets_at": "2030-01-05T00:00:00Z"}})).into_response()
}

/// Backend Codex tiruan: menolak body di luar kontrak dan selalu menjawab SSE.
async fn mock_codex(State(m): State<Mock>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    m.bodies.lock().unwrap().push((bearer(&h), b.clone()));
    let valid = b["stream"] == true && b["store"] == false && b.get("max_output_tokens").is_none() && b.get("temperature").is_none() && h.get("chatgpt-account-id").is_some_and(|v| v == "acc-123");
    if !valid {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": "unsupported parameter"}}))).into_response();
    }
    let item = json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Halo dari Codex"}]});
    let evs = [
        json!({"type": "response.created", "response": {"id": "resp_1"}}),
        json!({"type": "response.output_text.delta", "delta": "Halo dari Codex"}),
        json!({"type": "response.output_item.done", "item": item}),
        json!({"type": "response.completed", "response": {"id": "resp_1", "status": "completed", "model": b["model"], "output": [], "usage": {"input_tokens": 9, "output_tokens": 4}}}),
    ];
    let s: String = evs.iter().map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap())).collect();
    Response::builder().header("content-type", "text/event-stream").body(Body::from(s)).unwrap()
}

async fn mock_systemone(State(m): State<Mock>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    m.bodies.lock().unwrap().push((bearer(&h), b.clone()));
    Json(json!({"answers": {"butuh_kode": true}, "model": b["model"], "usage": {"input_tokens": 12, "output_tokens": 3}})).into_response()
}

async fn mock_model_list(h: HeaderMap, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> Response {
    if bearer(&h) == "import-openai" {
        return Json(json!({"data": [{"id": "org/model-a"}, {"id": "model-b"}, {"id": "model-b"}]})).into_response();
    }
    if h.get("x-api-key").and_then(|v| v.to_str().ok()) == Some("import-claude")
        && h.get("anthropic-version").and_then(|v| v.to_str().ok()) == Some("2023-06-01")
    {
        return match q.get("after_id").map(String::as_str) {
            None => Json(json!({"data": [{"id": "claude-a", "display_name": "Claude A"}], "has_more": true, "last_id": "claude-a"})).into_response(),
            Some("claude-a") => Json(json!({"data": [{"id": "claude-b", "display_name": "Claude B"}], "has_more": false})).into_response(),
            _ => StatusCode::BAD_REQUEST.into_response(),
        };
    }
    StatusCode::UNAUTHORIZED.into_response()
}

async fn spawn_mock() -> (String, Mock) {
    let m = Mock::default();
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_openai))
        .route("/v1/messages", post(mock_claude))
        .route("/v1/models", axum::routing::get(mock_model_list))
        .route("/v1/embeddings", post(mock_embeddings))
        .route("/mcp", post(mock_mcp))
        .route("/oauth/token", post(mock_openai_token))
        .route("/anthropic/v1/oauth/token", post(mock_anthropic_token))
        .route("/codex/responses", post(mock_codex))
        .route("/wham/usage", axum::routing::get(mock_chatgpt_usage))
        .route("/anthropic/api/oauth/usage", axum::routing::get(mock_claude_usage))
        .route("/v1/systemone", post(mock_systemone))
        .with_state(m.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}"), m)
}

struct Env {
    gw: String,
    mock: String,
    mock_state: Mock,
    admin: String,
    http: reqwest::Client,
}

/// Secret bersama gateway dan dashboard di lingkungan tes.
const PROXY_SECRET: &str = "rahasia-dashboard-tes";

async fn setup() -> Env {
    let admin_url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://postgres@127.0.0.1:5433/postgres".into());
    let name = format!("nrtest_{}", uuid::Uuid::new_v4().simple());
    let pool = sqlx::PgPool::connect(&admin_url).await.expect("postgres untuk tes");
    sqlx::query(&format!("CREATE DATABASE {name}")).execute(&pool).await.unwrap();
    let mut u = url::Url::parse(&admin_url).unwrap();
    u.set_path(&name);
    let (mock, mock_state) = spawn_mock().await;
    let mut cfg = Config::for_tests(u.as_str());
    cfg.openai_auth_url = mock.clone();
    cfg.anthropic_auth_url = format!("{mock}/anthropic");
    cfg.proxy_secret = Some(PROXY_SECRET.into());
    let (state, _) = keiko_gateway::build_state(cfg, None).await.unwrap();
    let app = keiko_gateway::build_router(state);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
    let http = reqwest::Client::new();
    let gw = format!("http://{addr}");
    let r: Value = http.post(format!("{gw}/admin/api/auth/login")).json(&json!({"email": "admin@test.local", "password": "admin-pass-123"})).send().await.unwrap().json().await.unwrap();
    let admin = r["token"].as_str().expect("login admin").to_string();
    let e = Env { gw, mock, mock_state, admin, http };
    e.change_password(&e.admin, "admin-pass-123", "kuda-laut-biru-7").await;
    e
}

impl Env {
    async fn login(&self, email: &str, password: &str) -> reqwest::Response {
        self.http.post(format!("{}/admin/api/auth/login", self.gw)).json(&json!({"email": email, "password": password})).send().await.unwrap()
    }
    async fn try_change_password(&self, token: &str, old: &str, new: &str) -> reqwest::Response {
        self.http.post(format!("{}/admin/api/auth/change-password", self.gw)).bearer_auth(token).json(&json!({"current_password": old, "new_password": new})).send().await.unwrap()
    }
    async fn change_password(&self, token: &str, old: &str, new: &str) {
        assert_eq!(self.try_change_password(token, old, new).await.status(), 200);
    }
    /// Buat pengguna yang sudah mengganti password awalnya. Mengembalikan (id, token).
    async fn user(&self, email: &str, role: &str) -> (String, String) {
        let u = self.admin_post("/users", json!({"email": email, "role": role, "password": "password-panjang-1"})).await;
        let r: Value = self.login(email, "password-panjang-1").await.json().await.unwrap();
        let tok = r["token"].as_str().unwrap().to_string();
        self.change_password(&tok, "password-panjang-1", "password-panjang-2").await;
        (u["id"].as_str().unwrap().to_string(), tok)
    }
    async fn admin_post(&self, path: &str, body: Value) -> Value {
        let r = self.http.post(format!("{}/admin/api{path}", self.gw)).bearer_auth(&self.admin).json(&body).send().await.unwrap();
        let st = r.status();
        let v: Value = r.json().await.unwrap_or(Value::Null);
        assert!(st.is_success(), "POST {path} gagal: {st} {v}");
        v
    }
    async fn admin_get(&self, path: &str) -> Value {
        self.http.get(format!("{}/admin/api{path}", self.gw)).bearer_auth(&self.admin).send().await.unwrap().json().await.unwrap()
    }
    async fn node(&self, id: &str, format: &str) {
        self.admin_post("/provider-nodes", json!({"id": id, "name": id, "format": format, "base_url": format!("{}/v1", self.mock)})).await;
    }
    async fn conn(&self, provider: &str, key: &str, priority: i32) -> String {
        self.admin_post("/connections", json!({"provider_id": provider, "name": format!("{provider}-{key}"), "api_key": key, "priority": priority})).await["id"].as_str().unwrap().to_string()
    }
    async fn key(&self, extra: Value) -> String {
        let mut b = json!({"name": "tes"});
        if let (Some(o), Some(e)) = (b.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                o.insert(k.clone(), v.clone());
            }
        }
        self.admin_post("/keys", b).await["key"].as_str().unwrap().to_string()
    }
    async fn chat(&self, key: &str, model: &str, stream: bool) -> reqwest::Response {
        self.http.post(format!("{}/v1/chat/completions", self.gw)).bearer_auth(key).json(&json!({"model": model, "stream": stream, "messages": [{"role": "user", "content": "halo"}]})).send().await.unwrap()
    }
    async fn logs(&self) -> Vec<Value> {
        tokio::time::sleep(Duration::from_millis(900)).await;
        self.admin_get("/logs?limit=100").await.as_array().cloned().unwrap_or_default()
    }
}

#[tokio::test]
async fn key_auth_and_access_control() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    let r = e.http.post(format!("{}/v1/chat/completions", e.gw)).json(&json!({"model": "mock/gpt-test", "messages": []})).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r = e.chat("sk-9r-salah", "mock/gpt-test", false).await;
    assert_eq!(r.status(), 401);
    let k = e.key(json!({"allowed_models": ["mock/*"]})).await;
    let r = e.chat(&k, "mock/gpt-test", false).await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "Halo dunia");
    let r = e.chat(&k, "openai/gpt-4o", false).await;
    assert_eq!(r.status(), 403);
    let keys = e.admin_get("/keys").await;
    let id = keys[0]["id"].as_str().unwrap().to_string();
    e.admin_post(&format!("/keys/{id}/revoke"), json!({})).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let r = e.chat(&k, "mock/gpt-test", false).await;
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn account_fallback_and_cooldown() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "rl", 1).await;
    e.conn("mock", "ok", 2).await;
    let k = e.key(json!({})).await;
    let r = e.chat(&k, "mock/gpt-test", false).await;
    assert_eq!(r.status(), 200);
    let r = e.chat(&k, "mock/gpt-test", false).await;
    assert_eq!(r.status(), 200);
    let seen: Vec<String> = e.mock_state.bodies.lock().unwrap().iter().map(|x| x.0.clone()).collect();
    assert_eq!(seen, vec!["rl", "ok", "ok"], "akun rate-limited harus cooldown setelah gagal pertama");
    let logs = e.logs().await;
    let mut attempts: Vec<i64> = logs.iter().map(|l| l["attempt_count"].as_i64().unwrap()).collect();
    attempts.sort();
    assert_eq!(attempts, vec![1, 2]);
    let cds = e.admin_get("/analytics/cooldowns").await;
    assert_eq!(cds.as_array().unwrap().len(), 1);
    assert_eq!(cds[0]["status"], 429);
}

#[tokio::test]
async fn combo_provider_fallback_and_request_scoped_errors() {
    let e = setup().await;
    e.node("mockbad", "openai").await;
    e.node("mock", "openai").await;
    e.node("mockctx", "openai").await;
    e.conn("mockbad", "bad", 1).await;
    e.conn("mock", "ok", 1).await;
    e.conn("mockctx", "ctx", 1).await;
    e.admin_post("/combos", json!({"name": "utama", "strategy": "fallback", "models": ["mockbad/x", "mockctx/y", "mock/gpt-test"]})).await;
    let k = e.key(json!({})).await;
    let r = e.chat(&k, "utama", false).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["x-keiko-provider"], "mock");
    let r = e.chat(&k, "utama", false).await;
    assert_eq!(r.status(), 200);
    let seen: Vec<String> = e.mock_state.bodies.lock().unwrap().iter().map(|x| x.0.clone()).collect();
    assert_eq!(seen, vec!["bad", "ctx", "ok", "ctx", "ok"], "401 → cooldown akun; error konteks → tanpa cooldown tapi lanjut combo");
    let r = e.http.post(format!("{}/v1/chat/completions", e.gw)).bearer_auth(&k).json(&json!({"model": "mockbad/x", "models": ["mock/gpt-test"], "messages": [{"role": "user", "content": "x"}]})).send().await.unwrap();
    assert_eq!(r.status(), 200, "fallback ad-hoc lewat field models");
    let v = e.admin_post("/combos", json!({"name": "a", "models": ["b"]})).await;
    assert_eq!(v["ok"], true);
    let r = e.http.post(format!("{}/admin/api/combos", e.gw)).bearer_auth(&e.admin).json(&json!({"name": "b", "models": ["a"]})).send().await.unwrap();
    assert_eq!(r.status(), 400, "referensi combo melingkar ditolak");
}

#[tokio::test]
async fn translation_openai_client_to_claude_upstream_with_cache_tokens() {
    let e = setup().await;
    e.node("mockc", "claude").await;
    e.conn("mockc", "ck", 1).await;
    let k = e.key(json!({})).await;
    let r = e.chat(&k, "mockc/claude-test", false).await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["object"], "chat.completion");
    assert_eq!(v["choices"][0]["message"]["content"], "Hai");
    assert_eq!(v["usage"]["prompt_tokens"], 130);
    assert_eq!(v["usage"]["prompt_tokens_details"]["cached_tokens"], 100);
    let sent = e.mock_state.bodies.lock().unwrap()[0].1.clone();
    assert_eq!(sent["messages"][0]["content"][0]["text"], "halo");
    assert!(sent["max_tokens"].as_i64().unwrap() > 0);
    let r = e.chat(&k, "mockc/claude-test", true).await;
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    assert!(text.contains("\"content\":\"Hai\""), "stream OpenAI hasil terjemahan: {text}");
    assert!(text.trim_end().ends_with("data: [DONE]"));
    let logs = e.logs().await;
    assert_eq!(logs.len(), 2);
    for l in &logs {
        assert_eq!(l["input_tokens"], 130);
        assert_eq!(l["output_tokens"], 7);
        assert_eq!(l["cache_read_tokens"], 100);
        assert_eq!(l["cache_write_tokens"], 20);
        assert_eq!(l["provider"], "mockc");
    }
}

#[tokio::test]
async fn claude_client_stream_to_openai_upstream() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    let k = e.key(json!({})).await;
    let r = e
        .http
        .post(format!("{}/v1/messages", e.gw))
        .header("x-api-key", &k)
        .header("anthropic-version", "2023-06-01")
        .json(&json!({"model": "mock/gpt-test", "max_tokens": 50, "stream": true, "system": "singkat", "messages": [{"role": "user", "content": "halo"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    for ev in ["event: message_start", "event: content_block_start", "event: content_block_delta", "event: message_delta", "event: message_stop"] {
        assert!(text.contains(ev), "event {ev} hilang dalam: {text}");
    }
    assert!(text.contains("Halo"));
    assert!(text.contains("\"cache_read_input_tokens\":30"));
    let sent = e.mock_state.bodies.lock().unwrap()[0].1.clone();
    assert_eq!(sent["messages"][0]["role"], "system");
    assert_eq!(sent["stream_options"]["include_usage"], true);
}

#[tokio::test]
async fn budget_per_key_blocks_after_limit_and_request_logs_are_complete() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    e.admin_post("/pricing", json!({"provider_id": "mock", "model_id": "gpt-test", "input": 1000.0, "output": 1000.0, "cached": 500.0})).await;
    let k = e.key(json!({"budget": {"limit_usd": 0.1, "period": "monthly"}})).await;
    assert_eq!(e.chat(&k, "mock/gpt-test", false).await.status(), 200);
    assert!(e.chat(&k, "mock/gpt-test", true).await.text().await.unwrap().contains("[DONE]"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let r = e.chat(&k, "mock/gpt-test", false).await;
    assert_eq!(r.status(), 402);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"]["message"].as_str().unwrap().contains("Budget"));
    let budgets = e.admin_get("/budgets").await;
    assert_eq!(budgets[0]["spent_micros"], 2 * (20 * 1000 + 30 * 500 + 20 * 1000));
    let logs = e.logs().await;
    assert_eq!(logs.len(), 3);
    let ok = logs.iter().find(|l| l["status_code"] == 200 && l["stream"] == false).unwrap();
    assert_eq!(ok["input_tokens"], 50);
    assert_eq!(ok["cache_read_tokens"], 30);
    assert_eq!(ok["cost_micros"], 55000);
    let detail = e.admin_get(&format!("/logs/{}", ok["id"].as_str().unwrap())).await;
    assert_eq!(detail["request_body"]["messages"][0]["content"], "halo");
    assert_eq!(detail["request_headers"]["authorization"], "[redacted]");
    assert!(detail["response_body"].as_str().unwrap().contains("Halo dunia"));
    assert!(detail["latency_ms"].as_i64().unwrap() >= 0);
    assert!(detail["trace_id"].as_str().unwrap().len() == 32);
    let st = logs.iter().find(|l| l["stream"] == true).unwrap();
    assert!(st["ttft_ms"].as_i64().is_some());
    let sum = e.admin_get("/analytics/summary?hours=1").await;
    assert_eq!(sum["total"][0]["requests"], 3);
}

#[tokio::test]
async fn model_budget_falls_back_to_next_combo_member() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.node("mock2", "openai").await;
    e.conn("mock", "ok", 1).await;
    e.conn("mock2", "ok", 1).await;
    e.admin_post("/budgets", json!({"scope_type": "model", "scope_id": "mock/*", "period": "daily", "limit_usd": 0})).await;
    e.admin_post("/combos", json!({"name": "hemat", "models": ["mock/a", "mock2/b"]})).await;
    let k = e.key(json!({})).await;
    let r = e.chat(&k, "hemat", false).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["x-keiko-provider"], "mock2");
}

#[tokio::test]
async fn rate_limit_and_embeddings_passthrough() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    let k = e.key(json!({"rpm_limit": 2})).await;
    let r = e.http.post(format!("{}/v1/embeddings", e.gw)).bearer_auth(&k).json(&json!({"model": "mock/emb", "input": "abc"})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["data"][0]["embedding"][1], 0.2);
    assert_eq!(e.chat(&k, "mock/gpt-test", false).await.status(), 200);
    assert_eq!(e.chat(&k, "mock/gpt-test", false).await.status(), 429);
}

#[tokio::test]
async fn mcp_gateway_policy_and_audit() {
    let e = setup().await;
    e.admin_post("/mcp/servers", json!({"name": "mocksrv", "transport": "http", "url": format!("{}/mcp", e.mock), "headers": {"authorization": "Bearer upstream-secret"}})).await;
    let k = e.key(json!({"allowed_mcp_tools": ["mocksrv__echo"]})).await;
    let rpc = |body: Value| {
        let http = e.http.clone();
        let url = format!("{}/mcp", e.gw);
        let k = k.clone();
        async move { http.post(url).bearer_auth(k).json(&body).send().await.unwrap().json::<Value>().await.unwrap() }
    };
    let init = rpc(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})).await;
    assert_eq!(init["result"]["serverInfo"]["name"], "keiko-mcp-gateway");
    let list = rpc(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["mocksrv__echo"]);
    let call = rpc(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "mocksrv__echo", "arguments": {"text": "hai"}}})).await;
    assert_eq!(call["result"]["content"][0]["text"], "echo:hai");
    let denied = rpc(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "mocksrv__danger", "arguments": {}}})).await;
    assert_eq!(denied["error"]["code"], -32001);
    let r = e.http.post(format!("{}/mcp", e.gw)).json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).send().await.unwrap();
    assert_eq!(r.status(), 401);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let logs = e.admin_get("/mcp/logs").await;
    let statuses: Vec<&str> = logs.as_array().unwrap().iter().map(|l| l["status"].as_str().unwrap()).collect();
    assert!(statuses.contains(&"ok") && statuses.contains(&"denied"));
}

#[tokio::test]
async fn user_management_rbac() {
    let e = setup().await;
    let (_, tok) = e.user("anggota@test.local", "member").await;
    let r = e.http.post(format!("{}/admin/api/connections", e.gw)).bearer_auth(&tok).json(&json!({"provider_id": "openai", "name": "x", "api_key": "k"})).send().await.unwrap();
    assert_eq!(r.status(), 403);
    let r = e.http.post(format!("{}/admin/api/users", e.gw)).bearer_auth(&tok).json(&json!({"email": "x@y.z", "role": "admin"})).send().await.unwrap();
    assert_eq!(r.status(), 403);
    let r = e.http.post(format!("{}/admin/api/keys", e.gw)).bearer_auth(&tok).json(&json!({"name": "kunci saya"})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    e.key(json!({"name": "kunci admin"})).await;
    let mine: Value = e.http.get(format!("{}/admin/api/keys", e.gw)).bearer_auth(&tok).send().await.unwrap().json().await.unwrap();
    assert_eq!(mine.as_array().unwrap().len(), 1, "member hanya melihat key miliknya");
    let audit = e.admin_get("/audit").await;
    assert!(audit.as_array().unwrap().iter().any(|a| a["action"] == "user.create"));
    assert_eq!(e.login("anggota@test.local", "salah").await.status(), 401);
}

#[tokio::test]
async fn virtual_key_scopes_and_all_time_summary() {
    let e = setup().await;
    let (uid, tok) = e.user("ling@test.local", "member").await;
    let team = e.admin_post("/teams", json!({"name": "Platform"})).await["id"].as_str().unwrap().to_string();
    e.admin_post(&format!("/teams/{team}/members"), json!({"user_id": uid})).await;
    let project = e.admin_post("/projects", json!({"name": "Gateway", "team_id": team})).await["id"].as_str().unwrap().to_string();

    let own = e.admin_post("/keys", json!({"name": "org key", "scope": "organization"})).await;
    let own_key = own["key"].as_str().unwrap().to_string();
    e.admin_post("/keys", json!({"name": "team key", "scope": "team", "team_id": team})).await;
    let project_body = e.admin_post("/keys", json!({"name": "project key", "scope": "project", "project_id": project})).await;
    assert_eq!(project_body["key_prefix"].as_str().unwrap().is_empty(), false);

    let team_key = e.http.post(format!("{}/admin/api/keys", e.gw)).bearer_auth(&tok).json(&json!({"name": "my team key", "scope": "team", "team_id": team})).send().await.unwrap();
    assert_eq!(team_key.status(), 200, "anggota bisa membuat key untuk timnya");
    let project_denied = e.http.post(format!("{}/admin/api/keys", e.gw)).bearer_auth(&tok).json(&json!({"name": "x", "scope": "project", "project_id": project})).send().await.unwrap();
    assert_eq!(project_denied.status(), 403, "member tidak boleh membuat key proyek");
    let other = e.http.post(format!("{}/admin/api/keys", e.gw)).bearer_auth(&tok).json(&json!({"name": "x", "scope": "user", "owner_user_id": uuid::Uuid::new_v4()})).send().await.unwrap();
    assert_eq!(other.status(), 403, "member tidak boleh membuat key milik orang lain");

    let keys = e.admin_get("/keys").await;
    let find = |name: &str| keys.as_array().unwrap().iter().find(|k| k["name"] == name).unwrap().clone();
    assert_eq!(find("org key")["owner_user_id"], Value::Null);
    assert_eq!(find("team key")["team_id"], json!(team));
    assert_eq!(find("project key")["project_id"], json!(project));

    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    assert_eq!(e.chat(&own_key, "mock/gpt-test", false).await.status(), 200);
    e.logs().await;
    let sum = e.admin_get("/analytics/summary?hours=1").await;
    assert_eq!(sum["all_time"]["requests"], 1);
    assert_eq!(sum["top_models"][0]["name"], "mock/gpt-test");
    assert_eq!(sum["top_models"][0]["input_tokens"], 50);
    let none = e.admin_get("/analytics/summary?hours=0").await;
    assert_eq!(none["total"][0]["requests"], 1);
    let series = e.admin_get("/analytics/timeseries?hours=0").await;
    assert_eq!(series["unit"], "day");
}

#[tokio::test]
async fn login_lockout_unlock_and_audit() {
    let e = setup().await;
    let (id, _) = e.user("budi@test.local", "member").await;
    for _ in 0..4 {
        assert_eq!(e.login("budi@test.local", "salah").await.status(), 401);
    }
    assert_eq!(e.login("BUDI@test.local ", "password-panjang-2").await.status(), 200, "sukses sebelum batas mengosongkan hitungan");
    for _ in 0..5 {
        assert_eq!(e.login("budi@test.local", "salah").await.status(), 401);
    }
    let r = e.login("budi@test.local", "password-panjang-2").await;
    assert_eq!(r.status(), 429, "password benar pun ditolak selama terkunci");
    let wait: i64 = r.headers()["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1..=900).contains(&wait));
    assert_eq!(r.json::<Value>().await.unwrap()["error"]["code"], "locked");
    let users = e.admin_get("/users").await;
    let budi = users.as_array().unwrap().iter().find(|u| u["id"] == id.as_str()).unwrap();
    assert!(budi["locked_until"].is_string());

    e.admin_post(&format!("/users/{id}/unlock"), json!({})).await;
    assert_eq!(e.login("budi@test.local", "password-panjang-2").await.status(), 200);

    let audit = e.admin_get("/audit?action=auth.&q=budi").await;
    let rows = audit.as_array().unwrap();
    assert!(rows.iter().all(|a| a["action"].as_str().unwrap().starts_with("auth.") && a["ip"] == "127.0.0.1"));
    assert_eq!(rows.iter().filter(|a| a["action"] == "auth.locked").count(), 1);
    assert_eq!(rows.iter().filter(|a| a["action"] == "auth.login_failed").count(), 9);
}

#[tokio::test]
async fn unknown_email_locks_like_a_real_one_and_parallel_guesses_count() {
    let e = setup().await;
    let tries = futures::future::join_all((0..12).map(|_| e.login("tidak-ada@test.local", "x"))).await;
    let refused = tries.iter().filter(|r| r.status() == 401).count();
    assert_eq!(refused, 5, "hanya lima tebakan yang sampai ke verifikasi password");
    assert_eq!(e.login("tidak-ada@test.local", "x").await.status(), 429);
}

#[tokio::test]
async fn one_ip_cannot_spray_many_accounts() {
    let e = setup().await;
    let spray = |ip: &'static str, n: usize| {
        let (http, url) = (e.http.clone(), format!("{}/admin/api/auth/login", e.gw));
        async move { http.post(url).header("x-forwarded-for", ip).json(&json!({"email": format!("korban{n}@test.local"), "password": "x"})).send().await.unwrap().status() }
    };
    for n in 0..50 {
        assert_eq!(spray("203.0.113.7", n).await, 401);
    }
    assert_eq!(spray("203.0.113.7", 99).await, 429);
    assert_eq!(spray("203.0.113.8", 99).await, 401, "IP lain tidak ikut terkunci");
}

/// Dashboard tanpa reverse proxy tepercaya tidak meneruskan `X-Forwarded-For`, sehingga
/// gateway tidak tahu IP pengguna. Batas per IP tidak boleh menyatukan semua pengguna
/// dashboard, dan audit tidak boleh mencatat IP dashboard sebagai IP mereka.
#[tokio::test]
async fn dashboard_without_a_trusted_proxy_has_no_client_ip() {
    let e = setup().await;
    let via_dashboard = |n: usize| {
        let (http, url) = (e.http.clone(), format!("{}/admin/api/auth/login", e.gw));
        async move { http.post(url).header("x-keiko-proxy-secret", PROXY_SECRET).json(&json!({"email": format!("orang{n}@test.local"), "password": "x"})).send().await.unwrap().status() }
    };
    for n in 0..55 {
        assert_eq!(via_dashboard(n).await, 401, "percobaan ke-{n}");
    }
    for _ in 1..5 {
        assert_eq!(via_dashboard(0).await, 401);
    }
    assert_eq!(via_dashboard(0).await, 429, "batas per akun tetap berlaku");
    let audit = e.admin_get("/audit?action=auth.login_failed&q=orang7%40").await;
    let rows = audit.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0]["ip"].is_null(), "IP dashboard tidak dicatat sebagai IP pengguna: {}", rows[0]);
    let forwarded = e.http.post(format!("{}/admin/api/auth/login", e.gw)).header("x-keiko-proxy-secret", PROXY_SECRET).header("x-forwarded-for", "198.51.100.4").json(&json!({"email": "dari-proxy@test.local", "password": "x"})).send().await.unwrap();
    assert_eq!(forwarded.status(), 401);
    let audit = e.admin_get("/audit?action=auth.login_failed&q=dari-proxy").await;
    assert_eq!(audit[0]["ip"], "198.51.100.4", "IP dari reverse proxy tepercaya tetap dipakai");
}

#[tokio::test]
async fn first_password_must_be_changed_and_policy_applies() {
    let e = setup().await;
    let u = e.admin_post("/users", json!({"email": "sari@test.local", "role": "admin"})).await;
    let temp = u["temporary_password"].as_str().unwrap().to_string();
    let r: Value = e.login("sari@test.local", &temp).await.json().await.unwrap();
    assert_eq!(r["user"]["must_change_password"], true);
    let tok = r["token"].as_str().unwrap().to_string();
    let get = |p: &'static str| e.http.get(format!("{}/admin/api{p}", e.gw)).bearer_auth(&tok).send();
    let blocked = get("/users").await.unwrap();
    assert_eq!(blocked.status(), 403);
    assert_eq!(blocked.json::<Value>().await.unwrap()["error"]["code"], "password_change_required");
    assert_eq!(get("/auth/me").await.unwrap().status(), 200);

    let code = |r: reqwest::Response| async { r.json::<Value>().await.unwrap()["error"]["code"].as_str().unwrap_or("").to_string() };
    assert_eq!(code(e.try_change_password(&tok, &temp, "pendek").await).await, "password_too_short");
    assert_eq!(code(e.try_change_password(&tok, &temp, "Password123!").await).await, "password_common");
    assert_eq!(code(e.try_change_password(&tok, "bukan-ini", "kuda laut biru 7").await).await, "password_wrong");
    e.change_password(&tok, &temp, "kuda laut biru 7").await;
    assert_eq!(get("/users").await.unwrap().status(), 200);
    assert_eq!(code(e.try_change_password(&tok, "kuda laut biru 7", &temp).await).await, "password_reused");
}

#[tokio::test]
async fn admin_cannot_take_over_an_owner() {
    let e = setup().await;
    let (_, admin) = e.user("admin2@test.local", "admin").await;
    let me = e.admin_get("/auth/me").await;
    let owner = me["id"].as_str().unwrap();
    for action in ["reset-password", "unlock"] {
        let r = e.http.post(format!("{}/admin/api/users/{owner}/{action}", e.gw)).bearer_auth(&admin).send().await.unwrap();
        assert_eq!(r.status(), 403, "{action}");
    }
}

#[tokio::test]
async fn settings_validate_theme_and_login_limits() {
    let e = setup().await;
    let base = e.admin_get("/settings").await;
    let put = |patch: Value| {
        let mut b = base.clone();
        b.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
        e.http.put(format!("{}/admin/api/settings", e.gw)).bearer_auth(&e.admin).json(&b).send()
    };
    assert_eq!(put(json!({"theme_signals": ["red", "#3b82f6", "#ff8a5b"]})).await.unwrap().status(), 400);
    assert_eq!(put(json!({"login_max_attempts": 0})).await.unwrap().status(), 400);
    assert_eq!(put(json!({"theme_signals": ["#00ffaa", "#3b82f6", "#ff8a5b"]})).await.unwrap().status(), 200);
    assert_eq!(e.admin_get("/settings").await["theme_signals"][0], "#00ffaa");
}

impl Env {
    /// Login ChatGPT sampai selesai. Mengembalikan respons `finish`.
    async fn chatgpt(&self, code: &str, extra: Value) -> reqwest::Response {
        let start = self.admin_post("/connections/chatgpt/start", json!({})).await;
        let url = url::Url::parse(start["url"].as_str().unwrap()).unwrap();
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(q["redirect_uri"], "http://localhost:1455/auth/callback");
        assert_eq!(q["code_challenge_method"], "S256");
        let mut b = json!({"flow": start["flow"], "callback": format!("http://localhost:1455/auth/callback?code={code}&state={}", q["state"])});
        b.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        self.http.post(format!("{}/admin/api/connections/chatgpt/finish", self.gw)).bearer_auth(&self.admin).json(&b).send().await.unwrap()
    }
    /// Login Claude Code sampai selesai dengan port dashboard pilihan. Mengembalikan respons `finish`.
    async fn claude(&self, code: &str, extra: Value, port: &str) -> reqwest::Response {
        let start = self.admin_post(&format!("/connections/claude/start?port={port}"), json!({})).await;
        assert!(start["url"].as_str().unwrap().starts_with("https://claude.ai/oauth/authorize?"), "{:?}", start["url"]);
        let url = url::Url::parse(start["url"].as_str().unwrap()).unwrap();
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(q["redirect_uri"], format!("http://localhost:{port}/callback"));
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["code"], "true");
        let mut b = json!({"flow": start["flow"], "callback": format!("http://localhost:{port}/callback?code={code}&state={}", q["state"])});
        b.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        self.http.post(format!("{}/admin/api/connections/claude/finish", self.gw)).bearer_auth(&self.admin).json(&b).send().await.unwrap()
    }
    async fn point_codex_at_mock(&self, id: &str) {
        let r = self.http.patch(format!("{}/admin/api/connections/{id}", self.gw)).bearer_auth(&self.admin).json(&json!({"base_url_override": format!("{}/codex/responses", self.mock)})).send().await.unwrap();
        assert_eq!(r.status(), 200);
    }
    fn mock_calls(&self, name: &str) -> usize {
        self.mock_state.bodies.lock().unwrap().iter().filter(|b| b.0 == name).count()
    }
}

#[tokio::test]
async fn chatgpt_sign_in_then_chat_through_codex() {
    let e = setup().await;
    let r = e.chatgpt("ac_salah", json!({})).await;
    assert_eq!(r.status(), 400);
    assert_eq!(r.json::<Value>().await.unwrap()["error"]["code"], "oauth_exchange_failed");
    let r = e.chatgpt("ac_ok", json!({"flow": "rusak"})).await;
    assert_eq!(r.json::<Value>().await.unwrap()["error"]["code"], "oauth_flow_expired");

    let done: Value = e.chatgpt("ac_ok", json!({})).await.json().await.unwrap();
    assert_eq!(done["name"], "saya@contoh.id");
    let sent = e.mock_state.bodies.lock().unwrap().last().unwrap().1.clone();
    assert!(sent["code_verifier"].as_str().unwrap().len() >= 43);
    let id = done["id"].as_str().unwrap();
    e.point_codex_at_mock(id).await;

    let t = e.admin_post(&format!("/connections/{id}/test"), json!({})).await;
    assert_eq!(t["ok"], true, "{t}");
    let k = e.key(json!({})).await;
    let body = json!({"model": "cx/gpt-6-sol", "max_tokens": 50, "temperature": 0.1, "messages": [{"role": "system", "content": "singkat"}, {"role": "user", "content": "halo"}]});
    let v: Value = e.http.post(format!("{}/v1/chat/completions", e.gw)).bearer_auth(&k).json(&body).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "Halo dari Codex", "{v}");
    assert_eq!(v["usage"]["prompt_tokens"], 9);
    let text = e.chat(&k, "cx/gpt-5.6-sol", true).await.text().await.unwrap();
    assert!(text.contains("Halo dari Codex") && text.contains("[DONE]"), "{text}");

    let ask = |model: &str, effort: &str| {
        let (http, url, k) = (e.http.clone(), format!("{}/v1/chat/completions", e.gw), k.clone());
        let body = json!({"model": model, "reasoning_effort": effort, "messages": [{"role": "user", "content": "x"}]});
        async move { http.post(url).bearer_auth(k).json(&body).send().await.unwrap() }
    };
    let sent_effort = |slug: &str| e.mock_state.bodies.lock().unwrap().iter().rev().find(|b| b.1["model"] == slug).map(|b| b.1["reasoning"]["effort"].clone()).unwrap();
    let r = ask("cx/gpt-6-astra", "max").await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["x-keiko-reasoning-effort"], "max", "daftar model Codex mencantumkan max untuk gpt-6-astra");
    assert_eq!(sent_effort("gpt-6-astra"), "max");
    let r = ask("cx/gpt-6.3-astra", "none").await;
    assert_eq!(r.headers()["x-keiko-reasoning-effort"], "low", "header melaporkan level yang benar-benar dikirim ke Codex");
    assert_eq!(sent_effort("gpt-6.3-astra"), "low");
    let list: Value = e.http.get(format!("{}/v1/models", e.gw)).bearer_auth(&k).send().await.unwrap().json().await.unwrap();
    let card = |id: &str| list["data"].as_array().unwrap().iter().find(|m| m["id"] == id).cloned().unwrap();
    assert_eq!(card("cx/gpt-6-astra")["context_window"], 272_000, "context paket ChatGPT, bukan angka API");
    assert_eq!(card("cx/gpt-6-astra[1m]")["context_window"], 872_000);
    assert_eq!(card("cx/gpt-6.2-sol")["context_window"], 500_000);
    assert_eq!(card("cx/gpt-6.3-astra")["input_modalities"], json!(["text", "image", "audio"]));
    let levels = card("cx/gpt-6.3-astra")["reasoning"]["levels"].clone();
    assert_eq!(levels, json!(["low", "medium", "high", "xhigh", "max"]), "tanpa ultra dan persistent, yang hanya mode di klien Codex");

    let again: Value = e.chatgpt("ac_ok", json!({"connection_id": id})).await.json().await.unwrap();
    assert_eq!(again["id"], id);
    assert_eq!(e.admin_get("/connections").await.as_array().unwrap().len(), 1, "login ulang tidak menambah akun");
}

#[tokio::test]
async fn chatgpt_sign_in_needs_admin() {
    let e = setup().await;
    let (_, member) = e.user("anggota2@test.local", "member").await;
    for path in ["start", "finish"] {
        let r = e.http.post(format!("{}/admin/api/connections/chatgpt/{path}", e.gw)).bearer_auth(&member).json(&json!({"flow": "x", "callback": "x"})).send().await.unwrap();
        assert_eq!(r.status(), 403);
    }
}

#[tokio::test]
async fn parallel_requests_refresh_a_rotating_token_once() {
    let e = setup().await;
    let done: Value = e.chatgpt("ac_hampir_habis", json!({})).await.json().await.unwrap();
    e.point_codex_at_mock(done["id"].as_str().unwrap()).await;
    let k = e.key(json!({})).await;
    let all = futures::future::join_all((0..8).map(|_| e.chat(&k, "cx/gpt-5.6-sol", false))).await;
    assert!(all.iter().all(|r| r.status() == 200));
    assert_eq!(e.mock_calls("token:refresh_token"), 1);
    assert_eq!(e.mock_calls("access-2"), 8, "semua request memakai token baru");
}

#[tokio::test]
async fn models_listing_and_health() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    e.admin_post("/custom-models", json!({"provider_id": "mock", "model_id": "llama-lokal", "display_name": "Llama lokal", "input_price": 0.1, "output_price": 0.2})).await;
    e.admin_post("/combos", json!({"name": "utama", "models": ["mock/llama-lokal"]})).await;
    let k = e.key(json!({})).await;
    let v: Value = e.http.get(format!("{}/v1/models", e.gw)).bearer_auth(&k).send().await.unwrap().json().await.unwrap();
    let ids: Vec<&str> = v["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"utama") && ids.contains(&"mock/llama-lokal"), "{ids:?}");
    let h: Value = e.http.get(format!("{}/api/health", e.gw)).send().await.unwrap().json().await.unwrap();
    assert_eq!(h["ok"], true);
    let cat = e.admin_get("/catalog/providers").await;
    assert!(cat["providers"].as_array().unwrap().len() >= 35);
    assert!(cat["total_models"].as_u64().unwrap() > 1000);
}

#[tokio::test]
async fn custom_provider_imports_all_models_and_routes_with_saved_key() {
    let e = setup().await;
    let k = e.key(json!({})).await;
    for (prefix, format, key, base, models) in [
        ("Custom-OA", "openai", "import-openai", e.mock.clone(), ["org/model-a", "model-b"]),
        ("Custom-Ant", "claude", "import-claude", format!("{}/v1/models", e.mock), ["claude-a", "claude-b"]),
    ] {
        let id = prefix.to_lowercase();
        let mut req = json!({"id": prefix, "name": prefix, "format": format, "base_url": base, "api_key": "wrong"});
        let rejected = e.http.post(format!("{}/admin/api/provider-nodes", e.gw)).bearer_auth(&e.admin).json(&req).send().await.unwrap();
        assert_eq!(rejected.status(), 400);
        assert!(rejected.text().await.unwrap().contains("HTTP 401"));
        assert!(!e.admin_get("/provider-nodes").await.as_array().unwrap().iter().any(|p| p["id"] == id));
        assert!(!e.admin_get("/connections").await.as_array().unwrap().iter().any(|p| p["provider_id"] == id));
        req["api_key"] = json!(key);
        let result = e.admin_post("/provider-nodes", req).await;
        assert_eq!(result, json!({"id": id, "imported": 2}));
        let listing = e.admin_get(&format!("/catalog/models?provider={id}&connected=true")).await;
        assert_eq!(listing["total"], 2);
        for model in models {
            let public_id = format!("{id}/{model}");
            assert!(listing["models"].as_array().unwrap().iter().any(|m| m["id"] == public_id));
            let response = e.chat(&k, &public_id, false).await;
            assert_eq!(response.status(), 200, "{public_id}");
            assert!(e.mock_state.bodies.lock().unwrap().iter().any(|(sent_key, body)| sent_key == key && body["model"] == model));
        }
    }
}

#[tokio::test]
async fn gemini_and_ollama_clients_to_openai_upstream() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    let k = e.key(json!({})).await;
    let r = e.http.post(format!("{}/v1beta/models/mock/gpt-test:generateContent?key={k}", e.gw)).json(&json!({"contents": [{"role": "user", "parts": [{"text": "halo"}]}]})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["candidates"][0]["content"]["parts"][0]["text"], "Halo dunia");
    assert_eq!(v["usageMetadata"]["promptTokenCount"], 50);
    let r = e.http.post(format!("{}/v1beta/models/mock/gpt-test:streamGenerateContent?alt=sse", e.gw)).header("x-goog-api-key", &k).json(&json!({"contents": [{"role": "user", "parts": [{"text": "halo"}]}]})).send().await.unwrap();
    let t = r.text().await.unwrap();
    assert!(t.contains("\"text\":\"Halo\"") && t.contains("usageMetadata"), "{t}");
    let r = e.http.post(format!("{}/api/chat", e.gw)).bearer_auth(&k).json(&json!({"model": "mock/gpt-test", "stream": false, "messages": [{"role": "user", "content": "halo"}]})).send().await.unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["message"]["content"], "Halo dunia");
    assert_eq!(v["done"], true);
    let r = e.http.post(format!("{}/api/chat", e.gw)).bearer_auth(&k).json(&json!({"model": "mock/gpt-test", "messages": [{"role": "user", "content": "halo"}]})).send().await.unwrap();
    let t = r.text().await.unwrap();
    let last: Value = serde_json::from_str(t.lines().last().unwrap()).unwrap();
    assert_eq!(last["done"], true);
    assert_eq!(last["prompt_eval_count"], 50);
    let sent = &e.mock_state.bodies.lock().unwrap()[0].1;
    assert_eq!(sent["messages"][0]["content"], "halo");
}

impl Env {
    async fn put(&self, token: &str, path: &str, body: Value) -> reqwest::Response {
        self.http.put(format!("{}/admin/api{path}", self.gw)).bearer_auth(token).json(&body).send().await.unwrap()
    }
    async fn model_ids(&self, key: &str) -> Vec<String> {
        let v: Value = self.http.get(format!("{}/v1/models", self.gw)).bearer_auth(key).send().await.unwrap().json().await.unwrap();
        v["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_string()).collect()
    }
}

#[tokio::test]
async fn disabled_provider_is_hidden_and_refused_everywhere() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.node("mockmati", "openai").await;
    e.conn("mock", "ok", 1).await;
    e.conn("mockmati", "mati", 1).await;
    for m in ["gpt-test", "llama"] {
        e.admin_post("/custom-models", json!({"provider_id": "mockmati", "model_id": m})).await;
    }
    e.admin_post("/custom-models", json!({"provider_id": "mock", "model_id": "gpt-test"})).await;
    e.admin_post("/combos", json!({"name": "campur", "strategy": "fallback", "models": ["mockmati/gpt-test", "mock/gpt-test"]})).await;
    e.admin_post("/combos", json!({"name": "hanya-mati", "models": ["mockmati/llama"]})).await;
    e.http.put(format!("{}/admin/api/aliases", e.gw)).bearer_auth(&e.admin).json(&json!({"murah": "mockmati/llama"})).send().await.unwrap();
    let k = e.key(json!({})).await;
    let before = e.model_ids(&k).await;
    assert!(before.iter().any(|m| m == "mockmati/llama") && before.contains(&"hanya-mati".to_string()) && before.contains(&"murah".to_string()), "{before:?}");

    let (_, member) = e.user("anggota@test.local", "member").await;
    assert_eq!(e.put(&member, "/catalog/providers/mockmati/state", json!({"enabled": false})).await.status(), 403);
    assert_eq!(e.put(&e.admin, "/catalog/providers/tidak-ada/state", json!({"enabled": false})).await.status(), 404);
    assert_eq!(e.put(&e.admin, "/catalog/providers/mockmati/state", json!({"enabled": false})).await.status(), 200);

    let after = e.model_ids(&k).await;
    assert!(!after.iter().any(|m| m.starts_with("mockmati/")), "{after:?}");
    assert!(!after.contains(&"hanya-mati".to_string()) && !after.contains(&"murah".to_string()), "combo dan alias yang hanya ke provider mati ikut hilang: {after:?}");
    assert!(after.contains(&"campur".to_string()) && after.contains(&"mock/gpt-test".to_string()));
    let gem: Value = e.http.get(format!("{}/v1beta/models?key={k}", e.gw)).send().await.unwrap().json().await.unwrap();
    assert!(!gem.to_string().contains("mockmati/"), "{gem}");
    let tags: Value = e.http.get(format!("{}/api/tags", e.gw)).bearer_auth(&k).send().await.unwrap().json().await.unwrap();
    assert!(!tags.to_string().contains("mockmati/"), "{tags}");
    assert_eq!(e.http.get(format!("{}/v1/models/mockmati/llama", e.gw)).bearer_auth(&k).send().await.unwrap().status(), 404);

    assert_eq!(e.chat(&k, "mockmati/gpt-test", false).await.status(), 403);
    assert_eq!(e.chat(&k, "murah", false).await.status(), 403);
    assert_eq!(e.chat(&k, "hanya-mati", false).await.status(), 403);
    let r = e.chat(&k, "campur", false).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["x-keiko-provider"], "mock");
    let r = e.http.post(format!("{}/v1/chat/completions", e.gw)).bearer_auth(&k).json(&json!({"model": "mock/gpt-test", "models": ["mockmati/gpt-test"], "messages": [{"role": "user", "content": "x"}]})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let r = e.http.post(format!("{}/v1/embeddings", e.gw)).bearer_auth(&k).json(&json!({"model": "mockmati/llama", "input": "x"})).send().await.unwrap();
    assert_eq!(r.status(), 403, "passthrough juga ditolak");
    let r = e.http.post(format!("{}/v1/messages", e.gw)).bearer_auth(&k).json(&json!({"model": "mockmati/gpt-test", "max_tokens": 5, "messages": [{"role": "user", "content": "x"}]})).send().await.unwrap();
    assert_eq!(r.status(), 403);
    let seen: Vec<String> = e.mock_state.bodies.lock().unwrap().iter().map(|x| x.0.clone()).collect();
    assert!(!seen.contains(&"mati".to_string()), "provider mati tidak pernah dihubungi: {seen:?}");

    let cat = e.admin_get("/catalog/providers").await;
    let row = cat["providers"].as_array().unwrap().iter().find(|p| p["id"] == "mockmati").unwrap().clone();
    assert_eq!(row["enabled"], false);
    let audit = e.admin_get("/audit").await;
    assert!(audit.as_array().unwrap().iter().any(|a| a["action"] == "provider.disable" && a["target"] == "mockmati"));

    assert_eq!(e.put(&e.admin, "/catalog/providers/mockmati/state", json!({"enabled": true})).await.status(), 200);
    assert!(e.model_ids(&k).await.contains(&"murah".to_string()));
    assert_eq!(e.chat(&k, "mockmati/gpt-test", false).await.status(), 200);
}

/// Provider tanpa akun mati sampai akun pertamanya ditambahkan; pilihan admin, termasuk
/// mematikan provider yang punya akun, tetap berlaku setelah itu.
#[tokio::test]
async fn providers_without_an_account_start_off() {
    let e = setup().await;
    e.node("baru", "openai").await;
    e.node("dimatikan", "openai").await;
    let state = |cat: &Value, id: &str| cat["providers"].as_array().unwrap().iter().find(|p| p["id"] == id).map(|p| (p["enabled"].as_bool().unwrap(), p["state_set"].as_bool().unwrap())).unwrap();
    let cat = e.admin_get("/catalog/providers").await;
    assert_eq!(state(&cat, "baru"), (false, false), "tanpa akun: mati, belum dipilih admin");
    assert_eq!(state(&cat, "openai"), (false, false));
    assert_eq!(state(&cat, "llm7").0, cat["providers"].as_array().unwrap().iter().find(|p| p["id"] == "llm7").map(|p| p["auth_type"] == "none").unwrap(), "provider tanpa kunci nyala sendiri");

    assert_eq!(e.put(&e.admin, "/catalog/providers/dimatikan/state", json!({"enabled": false})).await.status(), 200);
    e.conn("baru", "k1", 1).await;
    e.conn("dimatikan", "k2", 1).await;
    let cat = e.admin_get("/catalog/providers").await;
    assert_eq!(state(&cat, "baru"), (true, false), "akun pertama menyalakan provider");
    assert_eq!(state(&cat, "dimatikan"), (false, true), "pilihan admin tetap berlaku setelah akun ditambahkan");

    e.admin_post("/custom-models", json!({"provider_id": "baru", "model_id": "gpt-test"})).await;
    e.admin_post("/custom-models", json!({"provider_id": "dimatikan", "model_id": "gpt-test"})).await;
    let k = e.key(json!({})).await;
    let ids = e.model_ids(&k).await;
    assert!(ids.contains(&"baru/gpt-test".to_string()) && !ids.iter().any(|m| m.starts_with("dimatikan/")), "{ids:?}");
    assert_eq!(e.chat(&k, "dimatikan/gpt-test", false).await.status(), 403);

    assert_eq!(e.put(&e.admin, "/catalog/providers/openai/state", json!({"enabled": true})).await.status(), 200);
    assert_eq!(state(&e.admin_get("/catalog/providers").await, "openai"), (true, true), "admin boleh menyalakan provider tanpa akun");
}

/// `/v1/models` membawa context, modalitas dan level reasoning dari metadata, dan level
/// yang diminta klien disesuaikan dengan yang didukung model di format provider.
#[tokio::test]
async fn model_metadata_and_reasoning_levels_follow_the_model() {
    let e = setup().await;
    e.node("oa", "openai").await;
    e.node("an", "claude").await;
    e.conn("oa", "k-oa", 1).await;
    e.conn("an", "k-an", 1).await;
    for (p, m) in [("oa", "gpt-6.3-astra"), ("oa", "gpt-6-luna"), ("an", "claude-opus-4-7"), ("oa", "model-buatan-sendiri")] {
        e.admin_post("/custom-models", json!({"provider_id": p, "model_id": m})).await;
    }
    let k = e.key(json!({})).await;
    let list: Value = e.http.get(format!("{}/v1/models", e.gw)).bearer_auth(&k).send().await.unwrap().json().await.unwrap();
    let card = |id: &str| list["data"].as_array().unwrap().iter().find(|m| m["id"] == id).cloned().unwrap();
    let astra = card("oa/gpt-6.3-astra");
    assert!(astra["context_window"].as_i64().unwrap() > 100_000, "{astra}");
    assert!(astra["input_modalities"].as_array().unwrap().contains(&json!("image")));
    assert_eq!(astra["reasoning"]["supported"], true);
    assert!(!astra["reasoning"]["levels"].as_array().unwrap().contains(&json!("none")));
    assert_eq!(card("oa/gpt-6-luna")["reasoning"]["can_disable"], true);
    let own = card("oa/model-buatan-sendiri");
    assert!(own.get("context_window").is_none() && own.get("reasoning").is_none(), "tanpa data tetap kosong: {own}");

    let ask = |model: &str, effort: &str| {
        let (http, url, k) = (e.http.clone(), format!("{}/v1/chat/completions", e.gw), k.clone());
        let body = json!({"model": model, "reasoning_effort": effort, "messages": [{"role": "user", "content": "x"}]});
        async move { http.post(url).bearer_auth(k).json(&body).send().await.unwrap() }
    };
    let last = |key: &str| e.mock_state.bodies.lock().unwrap().iter().rev().find(|b| b.0 == key).map(|b| b.1.clone()).unwrap();

    let r = ask("oa/gpt-6.3-astra", "none").await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["x-keiko-reasoning-effort"], "low", "model yang tak bisa mati memakai level terendahnya");
    assert_eq!(last("k-oa")["reasoning_effort"], "low");
    let r = ask("oa/gpt-6-luna", "none").await;
    assert_eq!(r.headers()["x-keiko-reasoning-effort"], "none");
    assert_eq!(last("k-oa")["reasoning_effort"], "none");

    let r = ask("an/claude-opus-4-7", "minimal").await;
    assert_eq!(r.status(), 200);
    let sent = last("k-an");
    assert_eq!(sent["output_config"]["effort"], "low", "{sent}");
    assert_eq!(sent["thinking"]["type"], "adaptive");

    let r = e.http.post(format!("{}/v1/messages", e.gw)).bearer_auth(&k).json(&json!({"model": "oa/gpt-6.3-astra", "max_tokens": 64, "output_config": {"effort": "max"}, "messages": [{"role": "user", "content": "x"}]})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(last("k-oa")["reasoning_effort"], "max", "effort Anthropic sampai ke provider OpenAI");

    let r = ask("oa/model-buatan-sendiri", "high").await;
    assert_eq!(r.headers()["x-keiko-reasoning-effort"], "high", "model tanpa data meneruskan level apa adanya");
}

#[tokio::test]
async fn playground_uses_the_session_budgets_and_logs() {
    let e = setup().await;
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    let (uid, member) = e.user("anggota@test.local", "member").await;
    let (_, viewer) = e.user("pembaca@test.local", "viewer").await;
    let body = json!({"model": "mock/gpt-test", "messages": [{"role": "system", "content": "singkat"}, {"role": "user", "content": "halo"}]});
    let url = format!("{}/admin/api/playground/chat/completions", e.gw);
    assert_eq!(e.http.post(&url).json(&body).send().await.unwrap().status(), 401);
    assert_eq!(e.http.post(&url).bearer_auth(&viewer).json(&body).send().await.unwrap().status(), 403);
    let r = e.http.post(&url).bearer_auth(&member).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "Halo dunia");
    let mut sbody = body.clone();
    sbody["stream"] = json!(true);
    let t = e.http.post(&url).bearer_auth(&member).json(&sbody).send().await.unwrap().text().await.unwrap();
    assert!(t.contains("dunia") && t.contains("[DONE]"), "{t}");
    let r = e.http.post(format!("{}/admin/api/playground/messages", e.gw)).bearer_auth(&member).json(&json!({"model": "mock/gpt-test", "max_tokens": 20, "messages": [{"role": "user", "content": "halo"}]})).send().await.unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["content"][0]["text"], "Halo dunia");
    let r = e.http.post(format!("{}/admin/api/playground/embeddings", e.gw)).bearer_auth(&member).json(&json!({"model": "mock/emb", "input": "halo"})).send().await.unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["data"][0]["embedding"], json!([0.1, 0.2]));

    let logs = e.logs().await;
    assert_eq!(logs.len(), 4);
    let detail = e.admin_get(&format!("/logs/{}", logs[0]["id"].as_str().unwrap())).await;
    assert_eq!(detail["user_agent"], "keiko-playground");
    assert_eq!(detail["user_id"], uid.as_str());

    e.admin_post("/budgets", json!({"scope_type": "user", "scope_id": uid, "limit_usd": 0.000001, "period": "monthly"})).await;
    e.admin_post("/pricing", json!({"provider_id": "mock", "model_id": "gpt-test", "input": 100.0, "output": 100.0})).await;
    let _ = e.http.post(&url).bearer_auth(&member).json(&body).send().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(e.http.post(&url).bearer_auth(&member).json(&body).send().await.unwrap().status(), 402, "budget pengguna berlaku di playground");
}

#[tokio::test]
async fn token_calculator_and_openapi_documents() {
    let e = setup().await;
    let count = |body: Value| {
        let e = &e;
        async move { e.http.post(format!("{}/admin/api/tokens/count", e.gw)).bearer_auth(&e.admin).json(&body).send().await.unwrap() }
    };
    let v: Value = count(json!({"model": "openai/gpt-4o", "text": "Hello, world!", "output_tokens": 1000})).await.json().await.unwrap();
    assert_eq!((v["tokens"].as_i64(), v["exact"].as_bool(), v["encoding"].as_str()), (Some(4), Some(true), Some("o200k_base")));
    assert!(v["cost"]["total_usd"].as_f64().unwrap() > 0.0, "{v}");
    let v: Value = count(json!({"model": "anthropic/claude-sonnet-4-6", "messages": [{"role": "user", "content": "halo"}]})).await.json().await.unwrap();
    assert_eq!(v["exact"], false);
    assert!(v["tokens"].as_i64().unwrap() > 0);
    e.node("mock", "openai").await;
    e.admin_post("/combos", json!({"name": "utama", "models": ["mock/x"]})).await;
    assert_eq!(count(json!({"model": "utama", "text": "x"})).await.status(), 400);
    assert_eq!(count(json!({"model": "openai/gpt-4o"})).await.status(), 400);

    let doc: Value = e.http.get(format!("{}/openapi.json", e.gw)).send().await.unwrap().json().await.unwrap();
    assert_eq!(doc["servers"][0]["url"], format!("{}/v1", e.gw));
    assert!(doc["paths"].get("/chat/completions").is_some());
    let doc: Value = e.http.get(format!("{}/openapi/anthropic.json", e.gw)).send().await.unwrap().json().await.unwrap();
    assert_eq!(doc["servers"][0]["url"], e.gw);
    let doc = e.admin_get("/docs/openapi?flavor=anthropic&base=https%3A%2F%2Fkeiko.contoh.id").await;
    assert_eq!(doc["servers"][0]["url"], "https://keiko.contoh.id");
    let r = e.http.get(format!("{}/admin/api/docs/openapi?flavor=openai&base=javascript:alert(1)", e.gw)).bearer_auth(&e.admin).send().await.unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn systemone_decision_models() {
    let e = setup().await;
    e.admin_post("/connections", json!({"provider_id": "openrouter", "name": "or", "api_key": "kunci-or", "priority": 1, "base_url_override": e.mock})).await;
    let k = e.key(json!({})).await;
    let url = format!("{}/v1/systemone", e.gw);
    let ask = json!({"model": "openrouter/typesafe/jev-1.13", "state": "Pengguna minta refactor modul auth", "questions": {"butuh_kode": "boolean"}});
    let r = e.http.post(&url).bearer_auth(&k).json(&json!({"model": "openrouter/typesafe/jev-1.13", "questions": {}})).send().await.unwrap();
    assert_eq!(r.status(), 400, "state wajib");
    let r = e.http.post(&url).bearer_auth(&k).json(&ask).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["answers"]["butuh_kode"], true);
    let sent = e.mock_state.bodies.lock().unwrap().last().cloned().unwrap();
    assert_eq!(sent.0, "kunci-or");
    assert_eq!(sent.1["model"], "typesafe/jev-1.13");
    assert_eq!(sent.1["state"], "Pengguna minta refactor modul auth");
    e.node("mock", "openai").await;
    e.conn("mock", "ok", 1).await;
    let r = e.http.post(&url).bearer_auth(&k).json(&json!({"model": "mock/x", "state": "s", "questions": {"q": "string"}})).send().await.unwrap();
    assert_eq!(r.status(), 501, "provider tanpa jalur System One");
    let (_, member) = e.user("anggota@test.local", "member").await;
    let r = e.http.post(format!("{}/admin/api/playground/systemone", e.gw)).bearer_auth(&member).json(&ask).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let logs = e.logs().await;
    let one = logs.iter().find(|l| l["endpoint"] == "/v1/systemone" && l["status_code"] == 200).unwrap();
    assert_eq!(one["input_tokens"], 12);
}

#[tokio::test]
async fn claude_sign_in_then_chat_through_claude_oauth() {
    let e = setup().await;
    let r = e.claude("ac_salah", json!({}), "3100").await;
    assert_eq!(r.status(), 400);
    let r = e.claude("ac_ok", json!({"flow": "rusak"}), "3100").await;
    assert_eq!(r.json::<Value>().await.unwrap()["error"]["code"], "oauth_flow_expired");

    let done: Value = e.claude("ac_ok", json!({}), "3100").await.json().await.unwrap();
    assert_eq!(done["name"], "saya@contoh.id");
    let id = done["id"].as_str().unwrap();
    // Arahkan koneksi ke server tiruan.
    let r = e.http.patch(format!("{}/admin/api/connections/{id}", e.gw)).bearer_auth(&e.admin).json(&json!({"base_url_override": format!("{}/v1/messages", e.mock)})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let k = e.key(json!({})).await;
    let body = json!({"model": "cc/claude-sonnet-5", "max_tokens": 30, "messages": [{"role": "user", "content": "halo"}]});
    let v: Value = e.http.post(format!("{}/v1/chat/completions", e.gw)).bearer_auth(&k).json(&body).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "Hai", "{v}");
    let sent = e.mock_state.bodies.lock().unwrap().last().unwrap().1.clone();
    let sys = sent["system"].as_array().unwrap();
    assert!(sys[0]["text"].as_str().unwrap().starts_with("x-anthropic-billing-header:"));
    assert_eq!(sys[1]["text"], "You are Claude Code, Anthropic's official CLI for Claude.");
    let md: Value = serde_json::from_str(sent["metadata"]["user_id"].as_str().unwrap()).unwrap();
    assert!(md["device_id"].is_string());
    // Header OAuth mengikuti 9router: beta per model, sesi, dan tanpa klaim arch/os palsu.
    let hdr = e.mock_state.headers.lock().unwrap().last().unwrap().clone();
    let beta = hdr.get("anthropic-beta").and_then(|b| b.to_str().ok()).unwrap_or("");
    assert!(beta.contains("claude-code-20250219") && beta.contains("oauth-2025-04-20"), "{beta}");
    assert!(hdr.get("x-claude-code-session-id").is_some(), "sesi dikirim");
    assert_eq!(hdr.get("user-agent").and_then(|v| v.to_str().ok()), Some("claude-cli/2.1.337 (external, cli)"));
    assert_eq!(hdr.get("accept").and_then(|v| v.to_str().ok()), Some("application/json"));
    assert!(e.mock_state.urls.lock().unwrap().last().is_some_and(|u| u.ends_with("/v1/messages?beta=true")), "{:?}", e.mock_state.urls.lock().unwrap());
    // Login ulang tidak menambah akun.
    let again: Value = e.claude("ac_ok", json!({"connection_id": id}), "3100").await.json().await.unwrap();
    assert_eq!(again["id"], id);
    assert_eq!(e.admin_get("/connections").await.as_array().unwrap().len(), 1, "login ulang tidak menambah akun");
}

#[tokio::test]
async fn claude_sign_in_needs_admin() {
    let e = setup().await;
    let (_, member) = e.user("anggota3@test.local", "member").await;
    for path in ["start", "finish"] {
        let r = e.http.post(format!("{}/admin/api/connections/claude/{path}", e.gw)).bearer_auth(&member).json(&json!({"flow": "x", "callback": "x"})).send().await.unwrap();
        assert_eq!(r.status(), 403);
    }
}

#[tokio::test]
async fn claude_parallel_requests_refresh_a_rotating_token_once() {
    let e = setup().await;
    let done: Value = e.claude("ac_hampir_habis", json!({}), "3000").await.json().await.unwrap();
    let id = done["id"].as_str().unwrap();
    e.http.patch(format!("{}/admin/api/connections/{id}", e.gw)).bearer_auth(&e.admin).json(&json!({"base_url_override": format!("{}/v1/messages", e.mock)})).send().await.unwrap();
    let k = e.key(json!({})).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let all: Vec<reqwest::Response> = futures::future::join_all((0..8).map(|_| e.http.post(format!("{}/v1/chat/completions", e.gw)).bearer_auth(&k).json(&json!({"model": "cc/claude-sonnet-5", "stream": false, "messages": [{"role": "user", "content": "halo"}]})).send())).await.into_iter().map(Result::unwrap).collect();
    assert!(all.iter().all(|r| r.status() == 200));
    let calls = |name: &str| e.mock_state.bodies.lock().unwrap().iter().filter(|b| b.0 == name).count();
    assert_eq!(calls("claude-token:refresh_token"), 1);
    assert_eq!(calls("sk-ant-oat01-access-2"), 8, "semua request memakai token baru");
}

/// A file shaped like 9router's Download Backup, with made-up credentials only.
fn ninerouter_backup(mock: &str) -> Value {
    json!({
        "settings": {"password": "should-not-matter"},
        "apiKeys": [{"id": "k1", "key": "sk-9router-client-key"}],
        "combos": [{"id": "x", "name": "combo", "models": []}],
        "providerNodes": [
            {"id": "openai-compatible-chat-n1", "type": "openai-compatible", "name": "Lab node", "prefix": "labnode", "apiType": "chat", "baseUrl": format!("{mock}/v1")},
            {"id": "openai-compatible-chat-n2", "type": "openai-compatible", "name": "Bad node", "prefix": "badnode", "apiType": "chat", "baseUrl": "file:///etc/passwd"}
        ],
        "proxyPools": [{"id": "relay", "type": "vercel", "proxyUrl": "https://relay.example", "isActive": true}],
        "customModels": [{"providerAlias": "labnode", "id": "gpt-test", "type": "llm", "name": "Lab model"}],
        "providerConnections": [
            {"id": "a1", "provider": "openai", "authType": "apikey", "name": "Work OpenAI", "priority": 2, "isActive": true, "apiKey": "sk-import-fake-1"},
            {"id": "a2", "provider": "openai", "authType": "apikey", "name": "Same key again", "isActive": true, "apiKey": "sk-import-fake-1"},
            {"id": "a3", "provider": "anthropic", "authType": "apikey", "name": "Off in 9router", "isActive": false, "apiKey": "sk-ant-import-fake"},
            {"id": "a4", "provider": "codex", "authType": "oauth", "email": "me@example.test", "isActive": true, "accessToken": "access-import-fake", "refreshToken": "refresh-import-fake", "expiresAt": "2030-01-01T00:00:00.000Z", "providerSpecificData": {"chatgptAccountId": "acct-import-1"}},
            {"id": "a5", "provider": "openai-compatible-chat-n1", "authType": "apikey", "name": "Lab key", "isActive": true, "apiKey": "lab-import-key"},
            {"id": "a6", "provider": "no-such-provider", "authType": "apikey", "name": "Unknown", "apiKey": "x-import-1"},
            {"id": "a7", "provider": "grok-web", "authType": "cookie", "name": "Cookie account", "cookie": "cookie-import-fake"},
            {"id": "a8", "provider": "github", "authType": "oauth", "name": "Copilot", "accessToken": "gh-import-fake", "refreshToken": "gh-refresh-fake"},
            {"id": "a9", "provider": "openai", "authType": "apikey", "name": "No key"},
            {"id": "a10", "provider": "groq", "authType": "apikey", "name": "Behind relay", "apiKey": "groq-import-fake", "providerSpecificData": {"proxyPoolId": "relay"}},
            {"id": "a11", "provider": "openai-compatible-chat-n2", "authType": "apikey", "name": "Bad node key", "apiKey": "bad-node-key"},
            {"id": "a12", "provider": "deepseek", "authType": "apikey", "name": "Already here", "apiKey": "ds-existing-key"},
            "not an object"
        ]
    })
}

#[tokio::test]
async fn ninerouter_backup_imports_accounts_without_leaking_secrets() {
    let e = setup().await;
    let secrets = ["sk-import-fake-1", "sk-ant-import-fake", "access-import-fake", "refresh-import-fake", "lab-import-key", "cookie-import-fake", "gh-import-fake", "groq-import-fake", "bad-node-key", "ds-existing-key", "sk-9router-client-key"];
    e.admin_post("/connections", json!({"provider_id": "deepseek", "name": "My DeepSeek", "api_key": "ds-existing-key"})).await;
    assert_eq!(e.put(&e.admin, "/catalog/providers/anthropic/state", json!({"enabled": false})).await.status(), 200);
    let backup = ninerouter_backup(&e.mock);
    let url = |p: &str| format!("{}/admin/api/import/9router{p}", e.gw);

    let r = e.http.post(url("/preview")).bearer_auth(&e.admin).json(&backup).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    for s in secrets {
        assert!(!text.contains(s), "the preview shows {s}");
    }
    let preview: Value = serde_json::from_str(&text).unwrap();
    let status = |name: &str| preview["items"].as_array().unwrap().iter().find(|i| i["name"] == name).map(|i| i["status"].as_str().unwrap().to_string()).unwrap_or_default();
    assert_eq!(status("Work OpenAI"), "ready");
    assert_eq!(status("Same key again"), "repeated");
    assert_eq!(status("Off in 9router"), "ready");
    assert_eq!(status("me@example.test"), "ready");
    assert_eq!(status("Lab key"), "ready");
    for name in ["Unknown", "Cookie account", "Copilot", "No key", "Behind relay", "Bad node key"] {
        assert_eq!(status(name), "unsupported", "{name}");
    }
    assert_eq!(status("Already here"), "in_keiko");
    assert_eq!(preview["counts"], json!({"ready": 4, "already_imported": 0, "in_keiko": 1, "repeated": 1, "unsupported": 7}));
    assert_eq!(preview["rotating_sign_ins"], true);

    let keys: Vec<Value> = preview["items"].as_array().unwrap().iter().map(|i| i["key"].clone()).collect();
    let r = e.http.post(url("")).bearer_auth(&e.admin).json(&json!({"file": backup, "keys": keys})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let text = r.text().await.unwrap();
    for s in secrets {
        assert!(!text.contains(s), "the import result shows {s}");
    }
    let done: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(done["imported"], 4);
    assert_eq!(done["custom_providers"], json!(["labnode"]));

    let conns = e.admin_get("/connections").await;
    let by = |name: &str| conns.as_array().unwrap().iter().find(|c| c["name"] == name).cloned().unwrap_or(Value::Null);
    assert_eq!(by("Work OpenAI")["priority"], 2);
    assert_eq!(by("Off in 9router")["is_active"], false);
    let codex = by("me@example.test");
    assert_eq!(codex["auth_type"], "oauth");
    assert_eq!(codex["extra_headers"]["chatgpt-account-id"], "acct-import-1");
    assert!(codex["oauth_token_url"].as_str().unwrap().starts_with(&e.mock), "token URL comes from Keiko's own setting");
    assert_eq!(conns.as_array().unwrap().len(), 5);
    let providers = e.admin_get("/catalog/providers").await;
    let anthropic = providers["providers"].as_array().unwrap().iter().find(|p| p["id"] == "anthropic").unwrap();
    assert_eq!(anthropic["enabled"], false, "a provider the admin turned off stays off");

    let k = e.key(json!({})).await;
    assert_eq!(e.chat(&k, "labnode/gpt-test", false).await.status(), 200);
    assert!(e.mock_state.bodies.lock().unwrap().iter().any(|(key, b)| key == "lab-import-key" && b["model"] == "gpt-test"));

    let again: Value = e.http.post(url("/preview")).bearer_auth(&e.admin).json(&backup).send().await.unwrap().json().await.unwrap();
    assert_eq!(again["counts"]["ready"], 0);
    assert_eq!(again["counts"]["already_imported"], 4);
    let r: Value = e.http.post(url("")).bearer_auth(&e.admin).json(&json!({"file": backup, "keys": keys})).send().await.unwrap().json().await.unwrap();
    assert_eq!(r["imported"], 0);
    assert_eq!(e.admin_get("/connections").await.as_array().unwrap().len(), 5, "importing again adds no copies");

    let audit = e.admin_get("/audit?limit=200").await.to_string();
    assert!(audit.contains("connection.import"));
    for s in secrets {
        assert!(!audit.contains(s), "the audit log shows {s}");
    }

    for (body, want) in [("{not json", "valid JSON"), ("[]", "9router backup"), ("{\"providerConnections\": \"sk-import-fake-1\"}", "9router backup")] {
        let r = e.http.post(url("/preview")).bearer_auth(&e.admin).header("content-type", "application/json").body(body).send().await.unwrap();
        assert_eq!(r.status(), 400);
        let t = r.text().await.unwrap();
        assert!(t.contains(want) && !t.contains("sk-import-fake-1"), "{t}");
    }
    let big = vec![b' '; 9 * 1024 * 1024];
    let r = e.http.post(url("/preview")).bearer_auth(&e.admin).body(big).send().await.unwrap();
    assert_eq!(r.status(), 413);
    let (_, member) = e.user("member@test.local", "member").await;
    let r = e.http.post(url("/preview")).bearer_auth(&member).json(&backup).send().await.unwrap();
    assert_eq!(r.status(), 403);
}

/// An unsigned token shaped like a ChatGPT access token, for a made-up workspace member.
fn fake_chatgpt_token(workspace: &str, user: &str) -> String {
    use base64::Engine;
    let claims = json!({"https://api.openai.com/auth": {"chatgpt_account_id": workspace, "chatgpt_user_id": user}});
    format!("e30.{}.sig", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string()))
}

#[tokio::test]
async fn ninerouter_import_tells_workspace_members_apart_and_maps_regions() {
    let e = setup().await;
    let member = |id: &str, email: &str, user: &str| {
        json!({"id": id, "provider": "codex", "authType": "oauth", "email": email, "accessToken": fake_chatgpt_token("team-1", user), "refreshToken": format!("refresh-{user}"), "expiresAt": "2030-01-01T00:00:00Z", "providerSpecificData": {"chatgptAccountId": "team-1"}})
    };
    let env = &e;
    let preview = |file: Value| async move {
        let v: Value = env.http.post(format!("{}/admin/api/import/9router/preview", env.gw)).bearer_auth(&env.admin).json(&file).send().await.unwrap().json().await.unwrap();
        v
    };
    let status = |v: &Value, name: &str| v["items"].as_array().unwrap().iter().find(|i| i["name"] == name).map(|i| i["status"].as_str().unwrap().to_string()).unwrap_or_default();

    let first = json!({"providerConnections": [member("m1", "ana@team.test", "user-ana")]});
    let r = e.admin_post("/import/9router", json!({"file": first, "keys": ["c0"]})).await;
    assert_eq!(r["imported"], 1);

    let later = json!({"providerConnections": [
        member("m2", "budi@team.test", "user-budi"),
        member("m3", "ana@team.test", "user-ana"),
    ]});
    let v = preview(later.clone()).await;
    assert_eq!(status(&v, "budi@team.test"), "ready", "another member of the same workspace is a different account");
    assert_eq!(status(&v, "ana@team.test"), "in_keiko", "the same person signed in again is the same account");

    let regions = json!({"providerConnections": [
        {"id": "x1", "provider": "xiaomi-tokenplan", "authType": "apikey", "name": "Xiaomi China", "apiKey": "xm-fake-1", "providerSpecificData": {"region": "cn"}},
        {"id": "x2", "provider": "xiaomi-tokenplan", "authType": "apikey", "name": "Xiaomi Mars", "apiKey": "xm-fake-2", "providerSpecificData": {"region": "mars"}},
        {"id": "x3", "provider": "openai", "authType": "apikey", "name": "OpenAI with region", "apiKey": "oa-fake-3", "providerSpecificData": {"region": "eu"}},
        {"id": "x4", "provider": "groq", "authType": "apikey", "name": "Groq with project", "apiKey": "gq-fake-4", "providerSpecificData": {"projectId": "p-1"}},
    ]});
    let v = preview(regions.clone()).await;
    assert_eq!(status(&v, "Xiaomi China"), "ready");
    for name in ["Xiaomi Mars", "OpenAI with region", "Groq with project"] {
        assert_eq!(status(&v, name), "unsupported", "{name}");
    }
    let reason = v["items"].as_array().unwrap().iter().find(|i| i["name"] == "Groq with project").unwrap()["reason"].as_str().unwrap().to_string();
    assert!(reason.contains("project ID"), "{reason}");
    e.admin_post("/import/9router", json!({"file": regions, "keys": ["c0"]})).await;
    let conns = e.admin_get("/connections").await;
    let xiaomi = conns.as_array().unwrap().iter().find(|c| c["name"] == "Xiaomi China").unwrap();
    assert_eq!(xiaomi["base_url_override"], "https://token-plan-cn.xiaomimimo.com/v1/chat/completions");
}

#[tokio::test]
async fn sign_in_quota_is_read_cached_and_never_shown_as_zero() {
    let e = setup().await;
    let done: Value = e.chatgpt("ac_ok", json!({})).await.json().await.unwrap();
    let codex = done["id"].as_str().unwrap().to_string();
    e.point_codex_at_mock(&codex).await;
    let claude: Value = e.claude("ac_ok", json!({}), "3000").await.json().await.unwrap();
    e.admin_post("/connections", json!({"provider_id": "openai", "name": "OpenAI key", "api_key": "sk-quota-fake"})).await;

    let r = e.http.get(format!("{}/admin/api/quota", e.gw)).bearer_auth(&e.admin).send().await.unwrap();
    let text = r.text().await.unwrap();
    for secret in ["access-1", "refresh-1", "sk-ant-oat01-access-1", "sk-quota-fake"] {
        assert!(!text.contains(secret), "the quota list shows {secret}");
    }
    let list: Value = serde_json::from_str(&text).unwrap();
    let by = |id: &str| list.as_array().unwrap().iter().find(|i| i["connection_id"] == id).cloned().unwrap();
    let c = by(&codex);
    assert_eq!(c["kind"], "chatgpt");
    assert_eq!(c["quota"]["status"], "ok", "{c}");
    assert_eq!(c["quota"]["reading"]["plan"], "plus");
    let labels: Vec<&str> = c["quota"]["reading"]["windows"].as_array().unwrap().iter().map(|w| w["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["5-hour", "Weekly", "Code review, weekly"]);
    assert_eq!(c["quota"]["reading"]["windows"][0]["used_percent"], 42.0);
    let sent = e.mock_state.bodies.lock().unwrap().iter().find(|b| b.0 == "usage:chatgpt").unwrap().1.clone();
    assert_eq!(sent, json!({"token": "access-1", "account": "acc-123"}));
    let cl = by(claude["id"].as_str().unwrap());
    assert_eq!(cl["kind"], "claude");
    assert_eq!(cl["quota"]["reading"]["windows"].as_array().unwrap().len(), 3);
    let key_account = list.as_array().unwrap().iter().find(|i| i["provider"] == "openai").unwrap();
    assert_eq!(key_account["quota"]["status"], "unsupported");

    e.admin_get("/quota").await;
    assert_eq!(e.mock_calls("usage:chatgpt"), 1, "a reading is reused for five minutes");

    *e.mock_state.usage_status.lock().unwrap() = 500;
    let q = e.admin_post(&format!("/quota/{codex}/refresh"), json!({})).await;
    assert_eq!(q["status"], "stale", "a failed read keeps the last good one: {q}");
    assert_eq!(q["reading"]["windows"][0]["used_percent"], 42.0);
    assert!(q["error"].as_str().unwrap().contains("HTTP 500"));
    assert_eq!(e.mock_calls("usage:chatgpt"), 2);

    let cid = claude["id"].as_str().unwrap();
    *e.mock_state.usage_status.lock().unwrap() = 429;
    let q = e.admin_post(&format!("/quota/{cid}/refresh"), json!({})).await;
    assert_eq!(q["status"], "stale");
    assert!(q["error"].as_str().unwrap().contains("3 minutes"));
    let before = e.mock_calls("usage:claude");
    e.admin_post(&format!("/quota/{cid}/refresh"), json!({})).await;
    assert_eq!(e.mock_calls("usage:claude"), before, "after a 429 Keiko waits before asking again");
}

#[tokio::test]
async fn a_quota_read_and_a_request_renew_a_rotating_token_once() {
    let e = setup().await;
    let done: Value = e.chatgpt("ac_hampir_habis", json!({})).await.json().await.unwrap();
    let id = done["id"].as_str().unwrap().to_string();
    e.point_codex_at_mock(&id).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let k = e.key(json!({})).await;
    let body = json!({"model": "cx/gpt-6-sol", "messages": [{"role": "user", "content": "halo"}]});
    let chat = e.http.post(format!("{}/v1/chat/completions", e.gw)).bearer_auth(&k).json(&body).send();
    let quota = e.http.get(format!("{}/admin/api/quota", e.gw)).bearer_auth(&e.admin).send();
    let (chat, quota) = tokio::join!(chat, quota);
    assert_eq!(chat.unwrap().status(), 200);
    let list: Value = quota.unwrap().json().await.unwrap();
    assert_eq!(list[0]["quota"]["status"], "ok", "{list}");
    assert_eq!(e.mock_calls("token:refresh_token"), 1, "the rotating refresh token is spent once");
    let usage = e.mock_state.bodies.lock().unwrap().iter().find(|b| b.0 == "usage:chatgpt").unwrap().1.clone();
    assert_eq!(usage["token"], "access-2", "the quota read uses the renewed token");
}
