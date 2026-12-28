//! MCP Gateway: satu endpoint MCP (Streamable HTTP, JSON-RPC 2.0) di `/mcp` yang
//! menggabungkan tool dari banyak server MCP upstream (HTTP atau stdio), dengan
//! autentikasi virtual key, kebijakan tool per key dan per server, kredensial
//! upstream terenkripsi, serta audit log setiap pemanggilan tool.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use dashmap::DashMap;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};
use uuid::Uuid;

use keiko_core::pricing::glob_match;
use keiko_core::sse::SseParser;

use crate::auth::{authenticate_key, extract_api_key, VirtualKey};
use crate::crypto::Crypto;
use crate::state::AppState;

pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SEP: &str = "__";

#[derive(Debug, Clone, Serialize)]
pub struct McpServerCfg {
    pub id: Uuid,
    pub name: String,
    pub transport: String,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    #[serde(skip)]
    pub env: HashMap<String, String>,
    #[serde(skip)]
    pub headers: HashMap<String, String>,
    pub denied_tools: Vec<String>,
    pub enabled: bool,
}

struct StdioClient {
    stdin: Mutex<ChildStdin>,
    pending: Arc<DashMap<i64, oneshot::Sender<Value>>>,
    next: AtomicI64,
    _child: Mutex<Child>,
}

#[derive(Default)]
pub struct McpManager {
    servers: RwLock<Vec<Arc<McpServerCfg>>>,
    sessions: DashMap<String, String>,
    stdio: DashMap<String, Arc<StdioClient>>,
    tools: DashMap<String, (Vec<Value>, Instant)>,
    next_id: AtomicI64,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    transport: String,
    url: Option<String>,
    command: Option<String>,
    args: Vec<String>,
    env_enc: Option<String>,
    headers_enc: Option<String>,
    denied_tools: Vec<String>,
    enabled: bool,
}

fn dec_map(c: &Crypto, e: &Option<String>) -> HashMap<String, String> {
    e.as_deref().and_then(|x| c.decrypt(x)).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

impl McpManager {
    pub async fn reload(&self, db: &PgPool, crypto: &Crypto) -> anyhow::Result<()> {
        let rows: Vec<Row> = sqlx::query_as("SELECT id, name, transport, url, command, args, env_enc, headers_enc, denied_tools, enabled FROM mcp_servers ORDER BY name").fetch_all(db).await?;
        let list: Vec<Arc<McpServerCfg>> = rows
            .into_iter()
            .map(|r| Arc::new(McpServerCfg { id: r.id, name: r.name, transport: r.transport, url: r.url, command: r.command, args: r.args, env: dec_map(crypto, &r.env_enc), headers: dec_map(crypto, &r.headers_enc), denied_tools: r.denied_tools, enabled: r.enabled }))
            .collect();
        *self.servers.write().expect("mcp lock") = list;
        self.sessions.clear();
        self.tools.clear();
        self.stdio.clear();
        Ok(())
    }

    pub fn servers(&self) -> Vec<Arc<McpServerCfg>> {
        self.servers.read().expect("mcp lock").clone()
    }

    fn id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    async fn http_post(&self, http: &reqwest::Client, s: &McpServerCfg, msg: &Value) -> anyhow::Result<(Option<Value>, Option<String>)> {
        let url = s.url.clone().ok_or_else(|| anyhow::anyhow!("server {} tidak punya URL", s.name))?;
        let mut req = http.post(&url).header("accept", "application/json, text/event-stream").header("content-type", "application/json").header("mcp-protocol-version", PROTOCOL_VERSION).json(msg);
        for (k, v) in &s.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(sid) = self.sessions.get(&s.name) {
            req = req.header("mcp-session-id", sid.as_str());
        }
        let resp = req.timeout(Duration::from_secs(120)).send().await?;
        let status = resp.status();
        let sid = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        if status == StatusCode::ACCEPTED {
            return Ok((None, sid));
        }
        if !status.is_success() {
            let t = resp.text().await.unwrap_or_default();
            anyhow::bail!("server MCP {} membalas {}: {}", s.name, status, t.chars().take(300).collect::<String>());
        }
        let is_sse = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).map(|c| c.contains("text/event-stream")).unwrap_or(false);
        let want = msg.get("id").cloned();
        if is_sse {
            let bytes = resp.bytes().await?;
            let mut p = SseParser::default();
            let mut evs = p.feed(&bytes);
            evs.extend(p.finish());
            for e in evs {
                if let Ok(v) = serde_json::from_str::<Value>(&e.data) {
                    if v.get("id") == want.as_ref() && (v.get("result").is_some() || v.get("error").is_some()) {
                        return Ok((Some(v), sid));
                    }
                }
            }
            anyhow::bail!("server MCP {} tidak mengirim respons", s.name)
        } else {
            Ok((Some(resp.json().await?), sid))
        }
    }

    async fn ensure_http_session(&self, http: &reqwest::Client, s: &McpServerCfg) -> anyhow::Result<()> {
        if self.sessions.contains_key(&s.name) {
            return Ok(());
        }
        let init = json!({"jsonrpc": "2.0", "id": self.id(), "method": "initialize", "params": {"protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "clientInfo": {"name": "keiko-mcp-gateway", "version": env!("CARGO_PKG_VERSION")}}});
        let (_, sid) = self.http_post(http, s, &init).await?;
        self.sessions.insert(s.name.clone(), sid.unwrap_or_default());
        let _ = self.http_post(http, s, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
        Ok(())
    }

    async fn stdio_client(&self, s: &McpServerCfg) -> anyhow::Result<Arc<StdioClient>> {
        if let Some(c) = self.stdio.get(&s.name) {
            return Ok(c.clone());
        }
        let cmd = s.command.clone().ok_or_else(|| anyhow::anyhow!("server {} tidak punya command", s.name))?;
        let mut child = Command::new(&cmd).args(&s.args).envs(&s.env).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true).spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("stdin tidak tersedia"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("stdout tidak tersedia"))?;
        let pending: Arc<DashMap<i64, oneshot::Sender<Value>>> = Arc::new(DashMap::new());
        let p2 = pending.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if let Ok(v) = serde_json::from_str::<Value>(&l) {
                    if let Some(id) = v.get("id").and_then(|i| i.as_i64()) {
                        if let Some((_, tx)) = p2.remove(&id) {
                            let _ = tx.send(v);
                        }
                    }
                }
            }
        });
        let c = Arc::new(StdioClient { stdin: Mutex::new(stdin), pending, next: AtomicI64::new(1), _child: Mutex::new(child) });
        self.stdio.insert(s.name.clone(), c.clone());
        let r = stdio_call(&c, "initialize", json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "clientInfo": {"name": "keiko-mcp-gateway", "version": env!("CARGO_PKG_VERSION")}})).await;
        if let Err(e) = r {
            self.stdio.remove(&s.name);
            return Err(e);
        }
        let mut w = c.stdin.lock().await;
        w.write_all(format!("{}\n", json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).as_bytes()).await?;
        drop(w);
        Ok(c)
    }

    /// Panggil method JSON-RPC pada server upstream, mengembalikan `result`.
    pub async fn call(&self, http: &reqwest::Client, s: &McpServerCfg, method: &str, params: Value) -> anyhow::Result<Value> {
        let resp = if s.transport == "stdio" {
            let c = self.stdio_client(s).await?;
            stdio_call(&c, method, params).await?
        } else {
            self.ensure_http_session(http, s).await?;
            let msg = json!({"jsonrpc": "2.0", "id": self.id(), "method": method, "params": params});
            match self.http_post(http, s, &msg).await {
                Ok((Some(v), _)) => v,
                Ok((None, _)) => anyhow::bail!("tidak ada respons"),
                Err(e) => {
                    self.sessions.remove(&s.name);
                    self.ensure_http_session(http, s).await?;
                    self.http_post(http, s, &msg).await.map_err(|_| e)?.0.ok_or_else(|| anyhow::anyhow!("tidak ada respons"))?
                }
            }
        };
        if let Some(err) = resp.get("error") {
            anyhow::bail!("{}", err.get("message").and_then(|m| m.as_str()).unwrap_or("error dari server MCP"));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    /// Daftar tool satu server (cache 60 detik).
    pub async fn list_tools(&self, http: &reqwest::Client, s: &McpServerCfg) -> anyhow::Result<Vec<Value>> {
        if let Some(e) = self.tools.get(&s.name) {
            if e.1.elapsed() < Duration::from_secs(60) {
                return Ok(e.0.clone());
            }
        }
        let r = self.call(http, s, "tools/list", json!({})).await?;
        let tools = r.get("tools").and_then(|t| t.as_array()).cloned().unwrap_or_default();
        self.tools.insert(s.name.clone(), (tools.clone(), Instant::now()));
        Ok(tools)
    }
}

async fn stdio_call(c: &StdioClient, method: &str, params: Value) -> anyhow::Result<Value> {
    let id = c.next.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    c.pending.insert(id, tx);
    let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    {
        let mut w = c.stdin.lock().await;
        w.write_all(format!("{msg}\n").as_bytes()).await?;
        w.flush().await?;
    }
    match tokio::time::timeout(Duration::from_secs(120), rx).await {
        Ok(Ok(v)) => Ok(v),
        _ => {
            c.pending.remove(&id);
            anyhow::bail!("timeout menunggu server MCP stdio")
        }
    }
}

fn tool_allowed(key: &VirtualKey, s: &McpServerCfg, tool: &str) -> bool {
    let full = format!("{}{SEP}{tool}", s.name);
    !s.denied_tools.iter().any(|p| glob_match(p, tool) || glob_match(p, &full)) && key.allows_tool(&full)
}

fn rpc_ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_err(id: &Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}})
}

async fn handle_one(state: &AppState, key: &VirtualKey, trace: &str, msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let id = match id {
        Some(i) => i,
        None => return None,
    };
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    Some(match method.as_str() {
        "initialize" => rpc_ok(&id, json!({
            "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!(PROTOCOL_VERSION)),
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "keiko-mcp-gateway", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Tool dari beberapa server MCP digabung dengan nama <server>__<tool>."
        })),
        "ping" => rpc_ok(&id, json!({})),
        "tools/list" => {
            let mut all = Vec::new();
            for s in state.mcp.servers().iter().filter(|s| s.enabled) {
                match state.mcp.list_tools(&state.http, s).await {
                    Ok(tools) => {
                        for mut t in tools {
                            let name = t.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                            if !tool_allowed(key, s, &name) {
                                continue;
                            }
                            t["name"] = json!(format!("{}{SEP}{name}", s.name));
                            let d = t.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string();
                            t["description"] = json!(format!("[{}] {d}", s.name));
                            all.push(t);
                        }
                    }
                    Err(e) => tracing::warn!(server = %s.name, error = %e, "tools/list gagal"),
                }
            }
            rpc_ok(&id, json!({"tools": all}))
        }
        "tools/call" => {
            let full = params.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let Some((server, tool)) = full.split_once(SEP) else { return Some(rpc_err(&id, -32602, "nama tool harus berbentuk <server>__<tool>")) };
            let Some(s) = state.mcp.servers().into_iter().find(|s| s.name == server && s.enabled) else { return Some(rpc_err(&id, -32602, "server MCP tidak dikenal atau nonaktif")) };
            if !tool_allowed(key, &s, tool) {
                audit(state, key, trace, server, tool, "denied", 0, params.get("arguments").cloned(), Some("ditolak kebijakan".into()));
                return Some(rpc_err(&id, -32001, &format!("tool {full} tidak diizinkan untuk key ini")));
            }
            let t0 = Instant::now();
            let span = tracing::info_span!("mcp.tool_call", otel.name = %format!("tools/call {full}"), mcp.server = %server, mcp.tool = %tool);
            let r = {
                use tracing::Instrument;
                state.mcp.call(&state.http, &s, "tools/call", json!({"name": tool, "arguments": params.get("arguments").cloned().unwrap_or(json!({}))})).instrument(span).await
            };
            let ms = t0.elapsed().as_millis() as i64;
            metrics::histogram!("keiko_mcp_tool_duration_seconds", "server" => server.to_string()).record(ms as f64 / 1000.0);
            match r {
                Ok(v) => {
                    let st = if v.get("isError").and_then(|b| b.as_bool()).unwrap_or(false) { "tool_error" } else { "ok" };
                    audit(state, key, trace, server, tool, st, ms, params.get("arguments").cloned(), None);
                    metrics::counter!("keiko_mcp_tool_calls_total", "server" => server.to_string(), "status" => st).increment(1);
                    rpc_ok(&id, v)
                }
                Err(e) => {
                    audit(state, key, trace, server, tool, "error", ms, params.get("arguments").cloned(), Some(e.to_string()));
                    metrics::counter!("keiko_mcp_tool_calls_total", "server" => server.to_string(), "status" => "error").increment(1);
                    rpc_err(&id, -32603, &e.to_string())
                }
            }
        }
        "resources/list" => rpc_ok(&id, json!({"resources": []})),
        "resources/templates/list" => rpc_ok(&id, json!({"resourceTemplates": []})),
        "prompts/list" => rpc_ok(&id, json!({"prompts": []})),
        _ => rpc_err(&id, -32601, &format!("method {method} tidak didukung")),
    })
}

#[allow(clippy::too_many_arguments)]
fn audit(state: &AppState, key: &VirtualKey, trace: &str, server: &str, tool: &str, status: &str, ms: i64, args: Option<Value>, err: Option<String>) {
    let db = state.db.clone();
    let (k, t, s, tl, st) = (key.id, trace.to_string(), server.to_string(), tool.to_string(), status.to_string());
    tokio::spawn(async move {
        let _ = sqlx::query("INSERT INTO mcp_call_logs (id, trace_id, key_id, server, tool, status, latency_ms, arguments, error) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(Uuid::new_v4())
            .bind(t)
            .bind(k)
            .bind(s)
            .bind(tl)
            .bind(st)
            .bind(ms)
            .bind(args)
            .bind(err)
            .execute(&db)
            .await;
    });
}

/// Handler `POST /mcp`.
pub async fn endpoint(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let key = match authenticate_key(&state, extract_api_key(&headers, None)).await {
        Ok(Some(k)) => k,
        Ok(None) => return (StatusCode::UNAUTHORIZED, Json(json!({"error": "MCP gateway selalu butuh virtual key"}))).into_response(),
        Err(e) => return (StatusCode::UNAUTHORIZED, Json(json!({"error": e.message()}))).into_response(),
    };
    let span = tracing::info_span!("mcp.request", otel.name = "POST /mcp");
    let trace = crate::telemetry::link_parent(&span, &headers);
    let sid = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).map(|s| s.to_string()).unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    let out = match body {
        Value::Array(items) => {
            let mut res = Vec::new();
            for m in items {
                if let Some(r) = handle_one(&state, &key, &trace, m).await {
                    res.push(r);
                }
            }
            if res.is_empty() { None } else { Some(Value::Array(res)) }
        }
        m => handle_one(&state, &key, &trace, m).await,
    };
    let mut r = match out {
        Some(v) => Json(v).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    };
    if let Ok(v) = sid.parse() {
        r.headers_mut().insert("mcp-session-id", v);
    }
    r
}

/// `GET /mcp`: stream notifikasi server→klien tidak didukung.
pub async fn endpoint_get() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, "SSE stream tidak didukung; gunakan POST").into_response()
}
