//! Log request, analitik pemakaian, status cooldown akun, server MCP, audit log dan info sistem.

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;
use uuid::Uuid;

use crate::auth::{Admin, ApiError, Role};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct LogQuery {
    pub limit: Option<i64>,
    pub before: Option<chrono::DateTime<chrono::Utc>>,
    pub key_id: Option<Uuid>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub status: Option<String>,
    pub q: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
pub struct LogSummary {
    pub id: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub trace_id: Option<String>,
    pub key_id: Option<Uuid>,
    pub key_name: Option<String>,
    pub endpoint: String,
    pub client_format: String,
    pub requested_model: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub combo: Option<String>,
    pub stream: bool,
    pub status_code: i32,
    pub error: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_micros: i64,
    pub latency_ms: i64,
    pub ttft_ms: Option<i64>,
    pub attempt_count: i32,
}

pub async fn list_logs(State(s): State<AppState>, a: Admin, Query(q): Query<LogQuery>) -> Result<Json<Vec<LogSummary>>, ApiError> {
    let own = a.role < Role::Admin;
    let status_filter = match q.status.as_deref() {
        Some("ok") => Some((200, 399)),
        Some("error") => Some((400, 999)),
        _ => None,
    };
    let rows = sqlx::query_as::<_, LogSummary>(
        "SELECT l.id, l.created_at, l.trace_id, l.key_id, k.name AS key_name, l.endpoint, l.client_format, l.requested_model, l.provider, l.model, l.combo, l.stream, l.status_code, l.error,
                l.input_tokens, l.output_tokens, l.cache_read_tokens, l.cache_write_tokens, l.reasoning_tokens, l.cost_micros, l.latency_ms, l.ttft_ms, jsonb_array_length(l.attempts) AS attempt_count
         FROM request_logs l LEFT JOIN virtual_keys k ON k.id = l.key_id
         WHERE (l.org_id = $1 OR l.org_id IS NULL)
           AND ($2::timestamptz IS NULL OR l.created_at < $2)
           AND ($3::uuid IS NULL OR l.key_id = $3)
           AND ($4::text IS NULL OR l.model = $4 OR l.requested_model = $4)
           AND ($5::text IS NULL OR l.provider = $5)
           AND ($6::int IS NULL OR l.status_code BETWEEN $6 AND $7)
           AND ($8 = false OR l.user_id = $9)
           AND ($10::text IS NULL OR l.trace_id = $10 OR l.requested_model ILIKE '%' || $10 || '%' OR l.error ILIKE '%' || $10 || '%')
         ORDER BY l.created_at DESC LIMIT $11",
    )
    .bind(a.org_id)
    .bind(q.before)
    .bind(q.key_id)
    .bind(&q.model)
    .bind(&q.provider)
    .bind(status_filter.map(|s| s.0))
    .bind(status_filter.map(|s| s.1).unwrap_or(999))
    .bind(own)
    .bind(a.user_id)
    .bind(q.q.as_deref().filter(|s| !s.is_empty()))
    .bind(q.limit.unwrap_or(100).clamp(1, 1000))
    .fetch_all(&s.db)
    .await?;
    Ok(Json(rows))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct LogDetail {
    pub id: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub trace_id: Option<String>,
    pub key_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub team_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub endpoint: String,
    pub client_format: String,
    pub requested_model: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub connection_id: Option<Uuid>,
    pub combo: Option<String>,
    pub stream: bool,
    pub status_code: i32,
    pub error: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_micros: i64,
    pub latency_ms: i64,
    pub ttft_ms: Option<i64>,
    pub upstream_latency_ms: Option<i64>,
    pub attempts: Value,
    pub request_headers: Value,
    pub request_body: Option<Value>,
    pub request_body_raw: Option<String>,
    pub response_body: Option<String>,
    pub response_truncated: bool,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

pub async fn get_log(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<LogDetail>, ApiError> {
    let row = sqlx::query_as::<_, LogDetail>("SELECT id, created_at, trace_id, key_id, user_id, team_id, project_id, endpoint, client_format, requested_model, provider, model, connection_id, combo, stream, status_code, error, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, cost_micros, latency_ms, ttft_ms, upstream_latency_ms, attempts, request_headers, request_body, request_body_raw, response_body, response_truncated, client_ip, user_agent FROM request_logs WHERE id = $1 AND (org_id = $2 OR org_id IS NULL)")
        .bind(id)
        .bind(a.org_id)
        .fetch_optional(&s.db)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if a.role < Role::Admin && row.user_id != Some(a.user_id) {
        return Err(ApiError::forbidden("log ini bukan milik Anda"));
    }
    Ok(Json(row))
}

#[derive(Deserialize)]
pub struct RangeQ {
    pub hours: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Group {
    name: Option<String>,
    requests: i64,
    errors: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    cost_micros: i64,
    avg_latency_ms: f64,
    p95_latency_ms: f64,
}

const GROUP_COLS: &str = "count(*)::bigint AS requests, count(*) FILTER (WHERE status_code >= 400)::bigint AS errors,
                COALESCE(sum(input_tokens),0)::bigint AS input_tokens, COALESCE(sum(output_tokens),0)::bigint AS output_tokens,
                COALESCE(sum(cache_read_tokens),0)::bigint AS cache_read_tokens, COALESCE(sum(cache_write_tokens),0)::bigint AS cache_write_tokens,
                COALESCE(sum(cost_micros),0)::bigint AS cost_micros, COALESCE(avg(latency_ms),0)::float8 AS avg_latency_ms,
                COALESCE(percentile_cont(0.95) WITHIN GROUP (ORDER BY latency_ms),0)::float8 AS p95_latency_ms";
const LOG_FILTER: &str = "(l.org_id = $1 OR l.org_id IS NULL) AND ($2 = 0 OR l.created_at > now() - make_interval(hours => $2)) AND ($3 = false OR l.user_id = $4)";

fn group_sql(col: &str, extra: &str) -> String {
    format!(
        "SELECT {col} AS name, {GROUP_COLS}
         FROM request_logs l LEFT JOIN virtual_keys k ON k.id = l.key_id LEFT JOIN teams t ON t.id = l.team_id
         WHERE {LOG_FILTER}
         GROUP BY 1 {extra} LIMIT 50"
    )
}

/// One row of totals that zeros itself when there are no requests, so the dashboard never waits.
fn totals_sql() -> String {
    format!("SELECT 'all' AS name, {GROUP_COLS} FROM request_logs l WHERE {LOG_FILTER}")
}

/// `hours = 0` means all time. Kept as `i32` because `make_interval(hours => …)` takes `integer`.
fn range_hours(q: &RangeQ) -> i32 {
    match q.hours {
        Some(0) => 0,
        Some(h) => h.clamp(1, 24 * 90) as i32,
        None => 24,
    }
}

pub async fn summary(State(s): State<AppState>, a: Admin, Query(q): Query<RangeQ>) -> Result<Json<Value>, ApiError> {
    let hours = range_hours(&q);
    let own = a.role < Role::Admin;
    let mut out = serde_json::Map::new();
    for (label, col) in [("total", "'total'"), ("by_model", "COALESCE(l.provider || '/' || l.model, l.requested_model)"), ("by_key", "k.name"), ("by_team", "t.name"), ("by_provider", "l.provider"), ("by_endpoint", "l.endpoint")] {
        let rows = sqlx::query_as::<_, Group>(&group_sql(col, "ORDER BY cost_micros DESC, requests DESC")).bind(a.org_id).bind(hours).bind(own).bind(a.user_id).fetch_all(&s.db).await?;
        out.insert(label.into(), json!(rows));
    }
    let all_time = sqlx::query_as::<_, Group>(&totals_sql()).bind(a.org_id).bind(0).bind(own).bind(a.user_id).fetch_one(&s.db).await?;
    out.insert("all_time".into(), json!(all_time));
    let top_models = sqlx::query_as::<_, Group>(&group_sql("COALESCE(l.provider || '/' || l.model, l.requested_model)", "ORDER BY COALESCE(sum(input_tokens),0) + COALESCE(sum(output_tokens),0) DESC, count(*) DESC"))
        .bind(a.org_id)
        .bind(0)
        .bind(own)
        .bind(a.user_id)
        .fetch_all(&s.db)
        .await?;
    out.insert("top_models".into(), json!(top_models));
    Ok(Json(Value::Object(out)))
}

#[derive(Serialize, sqlx::FromRow)]
struct Bucket {
    bucket: chrono::DateTime<chrono::Utc>,
    requests: i64,
    errors: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cost_micros: i64,
    avg_latency_ms: f64,
}

pub async fn timeseries(State(s): State<AppState>, a: Admin, Query(q): Query<RangeQ>) -> Result<Json<Value>, ApiError> {
    let hours = range_hours(&q);
    let unit = if hours > 0 && hours <= 168 { "hour" } else { "day" };
    let sql = format!(
        "SELECT date_trunc('{unit}', created_at) AS bucket, count(*)::bigint AS requests, count(*) FILTER (WHERE status_code >= 400)::bigint AS errors,
                COALESCE(sum(input_tokens),0)::bigint AS input_tokens, COALESCE(sum(output_tokens),0)::bigint AS output_tokens, COALESCE(sum(cache_read_tokens),0)::bigint AS cache_read_tokens,
                COALESCE(sum(cost_micros),0)::bigint AS cost_micros, COALESCE(avg(latency_ms),0)::float8 AS avg_latency_ms
         FROM request_logs WHERE (org_id = $1 OR org_id IS NULL) AND ($2 = 0 OR created_at > now() - make_interval(hours => $2)) AND ($3 = false OR user_id = $4) GROUP BY 1 ORDER BY 1"
    );
    let rows = sqlx::query_as::<_, Bucket>(&sql).bind(a.org_id).bind(hours).bind(a.role < Role::Admin).bind(a.user_id).fetch_all(&s.db).await?;
    Ok(Json(json!({"unit": unit, "points": rows})))
}

/// Status akun yang sedang cooldown (padanan halaman Quota di 9router).
pub async fn cooldowns(State(s): State<AppState>, _a: Admin) -> Json<Value> {
    let now = Instant::now();
    let rt = s.rt();
    let names: HashMap<String, (String, String)> = rt.connections.values().flatten().map(|c| (c.id.to_string(), (c.provider_id.clone(), c.name.clone()))).collect();
    let list: Vec<Value> = s
        .cooldowns
        .iter()
        .filter(|e| e.until > now)
        .map(|e| {
            let (cid, model) = e.key().split_once('|').map(|(a, b)| (a.to_string(), Some(b.to_string()))).unwrap_or((e.key().clone(), None));
            let (provider, name) = names.get(&cid).cloned().unwrap_or_default();
            json!({"connection_id": cid, "provider": provider, "name": name, "model": model, "remaining_ms": (e.until - now).as_millis() as u64, "level": e.level, "status": e.reason_status})
        })
        .collect();
    Json(json!(list))
}

/// Every active provider account with its state: paused after an error, and for ChatGPT
/// and Claude sign-ins the plan limits their usage endpoint reports. This page and
/// [`cooldowns`] read the same pauses; this one adds the limits.
pub async fn quota(State(s): State<AppState>, _a: Admin) -> Json<Value> {
    let rt = s.rt();
    let now = Instant::now();
    let conns: Vec<_> = rt.connections.values().flatten().cloned().collect();
    let names: HashMap<String, String> = conns.iter().filter_map(|c| Some((c.provider_id.clone(), rt.catalog.get(&c.provider_id)?.name.clone()))).collect();
    drop(rt);
    let quotas = futures::future::join_all(conns.iter().map(|c| crate::quota::get(&s, c, false))).await;
    let mut list: Vec<Value> = conns
        .iter()
        .zip(quotas)
        .map(|(c, q)| {
            let id = c.id.to_string();
            let paused: Vec<Value> = s
                .cooldowns
                .iter()
                .filter(|e| e.until > now && (e.key() == &id || e.key().starts_with(&format!("{id}|"))))
                .map(|e| json!({"model": e.key().split_once('|').map(|(_, m)| m.to_string()), "remaining_ms": (e.until - now).as_millis() as u64, "status": e.reason_status}))
                .collect();
            json!({
                "connection_id": id, "provider": c.provider_id, "provider_name": names.get(&c.provider_id).cloned().unwrap_or_else(|| c.provider_id.clone()),
                "name": c.name, "auth_type": c.auth_type, "kind": crate::quota::kind(c), "priority": c.priority, "paused": paused, "quota": q,
            })
        })
        .collect();
    list.sort_by_key(|v| (v["kind"].is_null(), v["provider_name"].as_str().unwrap_or("").to_lowercase(), v["priority"].as_i64().unwrap_or(0)));
    Json(json!(list))
}

/// Reads one sign-in's limits again now, unless its usage endpoint asked Keiko to wait.
pub async fn refresh_quota(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Member)?;
    let conn = s.rt().connections.values().flatten().find(|c| c.id == id).cloned().ok_or_else(ApiError::not_found)?;
    Ok(Json(json!(crate::quota::get(&s, &conn, true).await)))
}

#[derive(Deserialize)]
pub struct McpReq {
    pub name: String,
    pub transport: String,
    pub url: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    pub enabled: Option<bool>,
}

pub async fn list_mcp(State(s): State<AppState>, a: Admin) -> Result<Json<Value>, ApiError> {
    a.require(Role::Viewer)?;
    Ok(Json(json!(s.mcp.servers().iter().map(|x| json!({"id": x.id, "name": x.name, "transport": x.transport, "url": x.url, "command": x.command, "args": x.args, "denied_tools": x.denied_tools, "enabled": x.enabled, "env_keys": x.env.keys().collect::<Vec<_>>(), "header_keys": x.headers.keys().collect::<Vec<_>>()})).collect::<Vec<_>>())))
}

pub async fn create_mcp(State(s): State<AppState>, a: Admin, Json(r): Json<McpReq>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    if r.transport == "http" && r.url.as_deref().unwrap_or("").is_empty() {
        return Err(ApiError::bad("server http butuh url"));
    }
    if r.transport == "stdio" && r.command.as_deref().unwrap_or("").is_empty() {
        return Err(ApiError::bad("server stdio butuh command"));
    }
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO mcp_servers (id, name, transport, url, command, args, env_enc, headers_enc, denied_tools, enabled) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
        .bind(id)
        .bind(&r.name)
        .bind(&r.transport)
        .bind(&r.url)
        .bind(&r.command)
        .bind(&r.args)
        .bind(if r.env.is_empty() { None } else { Some(s.crypto.encrypt(&json!(r.env).to_string())) })
        .bind(if r.headers.is_empty() { None } else { Some(s.crypto.encrypt(&json!(r.headers).to_string())) })
        .bind(&r.denied_tools)
        .bind(r.enabled.unwrap_or(true))
        .execute(&s.db)
        .await?;
    s.mcp.reload(&s.db, &s.crypto).await?;
    super::audit(&s, &a, "mcp.create", &r.name, json!({"transport": r.transport})).await;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
pub struct McpUpdate {
    pub enabled: Option<bool>,
    pub denied_tools: Option<Vec<String>>,
    pub url: Option<String>,
    pub headers: Option<HashMap<String, String>>,
}

pub async fn update_mcp(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, Json(r): Json<McpUpdate>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("UPDATE mcp_servers SET enabled = COALESCE($2, enabled), denied_tools = COALESCE($3, denied_tools), url = COALESCE($4, url), headers_enc = COALESCE($5, headers_enc) WHERE id = $1")
        .bind(id)
        .bind(r.enabled)
        .bind(&r.denied_tools)
        .bind(&r.url)
        .bind(r.headers.map(|h| s.crypto.encrypt(&json!(h).to_string())))
        .execute(&s.db)
        .await?;
    s.mcp.reload(&s.db, &s.crypto).await?;
    super::audit(&s, &a, "mcp.update", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_mcp(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM mcp_servers WHERE id = $1").bind(id).execute(&s.db).await?;
    s.mcp.reload(&s.db, &s.crypto).await?;
    super::audit(&s, &a, "mcp.delete", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn mcp_tools(State(s): State<AppState>, a: Admin) -> Result<Json<Value>, ApiError> {
    a.require(Role::Viewer)?;
    let mut out = Vec::new();
    for srv in s.mcp.servers().iter().filter(|x| x.enabled) {
        match s.mcp.list_tools(&s.http, srv).await {
            Ok(tools) => out.push(json!({"server": srv.name, "ok": true, "tools": tools.iter().map(|t| json!({"name": t.get("name"), "description": t.get("description"), "denied": srv.denied_tools.iter().any(|p| keiko_core::pricing::glob_match(p, t.get("name").and_then(|n| n.as_str()).unwrap_or("")))})).collect::<Vec<_>>()})),
            Err(e) => out.push(json!({"server": srv.name, "ok": false, "error": e.to_string()})),
        }
    }
    Ok(Json(json!(out)))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct McpLog {
    id: Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
    trace_id: Option<String>,
    key_id: Option<Uuid>,
    server: String,
    tool: String,
    status: String,
    latency_ms: i64,
    arguments: Option<Value>,
    error: Option<String>,
}

pub async fn mcp_logs(State(s): State<AppState>, a: Admin) -> Result<Json<Vec<McpLog>>, ApiError> {
    a.require(Role::Viewer)?;
    Ok(Json(sqlx::query_as::<_, McpLog>("SELECT id, created_at, trace_id, key_id, server, tool, status, latency_ms, arguments, error FROM mcp_call_logs ORDER BY created_at DESC LIMIT 300").fetch_all(&s.db).await?))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct AuditRow {
    id: Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
    actor_email: Option<String>,
    action: String,
    target: String,
    details: Value,
    ip: Option<String>,
}

#[derive(Deserialize)]
pub struct AuditQuery {
    pub limit: Option<i64>,
    pub before: Option<chrono::DateTime<chrono::Utc>>,
    /// Awalan aksi, misalnya `auth.` untuk semua peristiwa login.
    pub action: Option<String>,
    pub q: Option<String>,
}

pub async fn audit_logs(State(s): State<AppState>, a: Admin, Query(q): Query<AuditQuery>) -> Result<Json<Vec<AuditRow>>, ApiError> {
    a.require(Role::Admin)?;
    let rows = sqlx::query_as::<_, AuditRow>(
        "SELECT a.id, a.created_at, u.email AS actor_email, a.action, a.target, a.details, a.ip
         FROM audit_logs a LEFT JOIN users u ON u.id = a.actor_user_id
         WHERE (u.org_id = $1 OR u.id IS NULL)
           AND ($2::timestamptz IS NULL OR a.created_at < $2)
           AND ($3::text IS NULL OR starts_with(a.action, $3))
           AND ($4::text IS NULL OR strpos(lower(concat_ws(' ', u.email, a.target, a.ip)), lower($4)) > 0)
         ORDER BY a.created_at DESC LIMIT $5",
    )
    .bind(a.org_id)
    .bind(q.before)
    .bind(q.action.filter(|x| !x.is_empty()))
    .bind(q.q.filter(|x| !x.is_empty()))
    .bind(q.limit.unwrap_or(500).clamp(1, 1000))
    .fetch_all(&s.db)
    .await?;
    Ok(Json(rows))
}

pub async fn system(State(s): State<AppState>, _a: Admin) -> Json<Value> {
    let rt = s.rt();
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_secs": s.started_at.elapsed().as_secs(),
        "providers": rt.catalog.providers().len(),
        "models": rt.catalog.model_count(),
        "connections": rt.connections.values().map(|v| v.len()).sum::<usize>(),
        "combos": rt.combos.len(),
        "mcp_servers": s.mcp.servers().len(),
        "otel_enabled": s.cfg.otlp_endpoint.is_some(),
        "oidc_enabled": s.cfg.oidc_issuer.is_some(),
    }))
}
