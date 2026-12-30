//! Katalog model, koneksi provider, provider node, model kustom, combo, alias,
//! harga, model nonaktif dan setting global.

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;
use uuid::Uuid;

use keiko_core::combo::{has_cycle, Strategy};

use crate::auth::{Admin, ApiError, Role};
use crate::claude;
use crate::codex;
use crate::executor;
use crate::state::{AppState, Settings};
use crate::zed;

async fn reload_rt(s: &AppState) -> Result<(), ApiError> {
    s.reload().await.map_err(ApiError::from)
}

pub async fn reload(State(s): State<AppState>, a: Admin) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    reload_rt(&s).await?;
    s.mcp.reload(&s.db, &s.crypto).await?;
    Ok(Json(json!({"ok": true})))
}

pub async fn catalog_providers(State(s): State<AppState>, _a: Admin) -> Json<Value> {
    let rt = s.rt();
    let list: Vec<Value> = rt
        .catalog
        .providers()
        .iter()
        .map(|p| {
            json!({
                "id": p.id, "alias": p.alias, "name": p.name, "website": p.website, "color": p.color,
                "category": p.category, "auth_type": p.auth_type, "format": p.format, "base_url": p.base_url,
                "has_free": p.has_free, "custom": p.custom, "supported": p.is_supported(),
                "model_count": p.models.len(), "connection_count": rt.connections.get(&p.id).map(|c| c.len()).unwrap_or(0),
                "service_kinds": p.service_kinds, "enabled": rt.provider_enabled(&p.id),
                "enabled_by_default": rt.provider_has_access(&p.id), "state_set": rt.provider_overrides.contains_key(&p.id),
            })
        })
        .collect();
    Json(json!({"providers": list, "total_models": rt.catalog.model_count()}))
}

#[derive(Deserialize)]
pub struct ModelQuery {
    pub q: Option<String>,
    pub provider: Option<String>,
    pub kind: Option<String>,
    pub connected: Option<bool>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

pub async fn catalog_models(State(s): State<AppState>, _a: Admin, Query(q): Query<ModelQuery>) -> Json<Value> {
    let rt = s.rt();
    let needle = q.q.unwrap_or_default().to_lowercase();
    let mut out = Vec::new();
    for p in rt.catalog.providers() {
        if q.provider.as_deref().map(|x| x != p.id).unwrap_or(false) {
            continue;
        }
        let connected = rt.connections.contains_key(&p.id);
        if q.connected.unwrap_or(false) && !connected {
            continue;
        }
        let prefix = p.alias.clone().unwrap_or_else(|| p.id.clone());
        for m in &p.models {
            if q.kind.as_deref().map(|k| k != m.kind).unwrap_or(false) {
                continue;
            }
            if !needle.is_empty() && !m.id.to_lowercase().contains(&needle) && !m.name.to_lowercase().contains(&needle) && !p.id.contains(&needle) {
                continue;
            }
            let price = rt.pricing.lookup(&p.id, &m.id);
            out.push(json!({
                "id": format!("{prefix}/{}", m.id), "model": m.id, "name": m.name, "kind": m.kind, "provider": p.id,
                "provider_name": p.name, "auth_type": p.auth_type, "custom": m.custom, "connected": connected, "context_window": m.context(), "meta": m.meta,
                "disabled": rt.disabled.contains(&(p.id.clone(), m.id.clone())), "provider_enabled": rt.provider_enabled(&p.id), "pricing": price,
            }));
        }
    }
    let total = out.len();
    let off = q.offset.unwrap_or(0).min(total);
    let lim = q.limit.unwrap_or(200).min(2000);
    let page: Vec<Value> = out.into_iter().skip(off).take(lim).collect();
    Json(json!({"total": total, "models": page, "meta_source": rt.catalog.meta_source()}))
}

#[derive(Deserialize)]
pub struct ProviderState {
    pub enabled: bool,
}

/// Nyalakan atau matikan provider untuk seluruh gateway. Provider yang mati hilang dari
/// semua daftar model dan pemanggilannya ditolak, termasuk lewat combo dan fallback.
/// Pilihan ini disimpan dan menggantikan bawaan (nyala bila provider punya akun).
pub async fn set_provider_state(State(s): State<AppState>, a: Admin, Path(id): Path<String>, Json(r): Json<ProviderState>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let pid = s.rt().catalog.get(&id).map(|p| p.id.clone()).ok_or_else(ApiError::not_found)?;
    sqlx::query("INSERT INTO provider_state (provider_id, enabled, changed_by) VALUES ($1, $2, $3) ON CONFLICT (provider_id) DO UPDATE SET enabled = EXCLUDED.enabled, changed_by = EXCLUDED.changed_by, changed_at = now()")
        .bind(&pid)
        .bind(r.enabled)
        .bind(a.user_id)
        .execute(&s.db)
        .await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, if r.enabled { "provider.enable" } else { "provider.disable" }, &pid, json!({})).await;
    Ok(Json(json!({"id": pid, "enabled": r.enabled})))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct ConnRow {
    pub id: Uuid,
    pub provider_id: String,
    pub name: String,
    pub auth_type: String,
    pub has_secret: bool,
    pub token_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub oauth_token_url: Option<String>,
    pub base_url_override: Option<String>,
    pub extra_headers: Value,
    pub proxy_url: Option<String>,
    pub priority: i32,
    pub is_active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub metadata: Value,
}

pub async fn list_connections(State(s): State<AppState>, a: Admin) -> Result<Json<Value>, ApiError> {
    a.require(Role::Viewer)?;
    let rows = sqlx::query_as::<_, ConnRow>("SELECT id, provider_id, name, auth_type, secret_enc IS NOT NULL AS has_secret, token_expires_at, oauth_token_url, base_url_override, extra_headers, proxy_url, priority, is_active, created_at, metadata FROM provider_connections ORDER BY provider_id, priority").fetch_all(&s.db).await?;
    let now = Instant::now();
    let list: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let cd = s.cooldowns.get(&r.id.to_string()).filter(|c| c.until > now).map(|c| json!({"remaining_ms": (c.until - now).as_millis() as u64, "level": c.level, "status": c.reason_status}));
            let mut v = serde_json::to_value(&r).unwrap_or(json!({}));
            v["cooldown"] = cd.unwrap_or(Value::Null);
            v
        })
        .collect();
    Ok(Json(json!(list)))
}

#[derive(Deserialize)]
pub struct NewConn {
    pub provider_id: String,
    pub name: String,
    #[serde(default = "apikey")]
    pub auth_type: String,
    pub api_key: Option<String>,
    pub refresh_token: Option<String>,
    pub token_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub oauth_token_url: Option<String>,
    pub oauth_client_id: Option<String>,
    pub base_url_override: Option<String>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    pub proxy_url: Option<String>,
    #[serde(default = "hundred")]
    pub priority: i32,
    pub is_active: Option<bool>,
}

fn apikey() -> String {
    "apikey".into()
}
fn hundred() -> i32 {
    100
}

pub async fn create_connection(State(s): State<AppState>, a: Admin, Json(r): Json<NewConn>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let rt = s.rt();
    let p = rt.catalog.get(&r.provider_id).ok_or_else(|| ApiError::bad(format!("provider '{}' tidak ada di katalog", r.provider_id)))?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO provider_connections (id, provider_id, name, auth_type, secret_enc, refresh_token_enc, token_expires_at, oauth_token_url, oauth_client_id, base_url_override, extra_headers, proxy_url, priority, is_active) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)")
        .bind(id)
        .bind(&p.id)
        .bind(&r.name)
        .bind(&r.auth_type)
        .bind(r.api_key.as_deref().filter(|k| !k.is_empty()).map(|k| s.crypto.encrypt(k)))
        .bind(r.refresh_token.as_deref().filter(|k| !k.is_empty()).map(|k| s.crypto.encrypt(k)))
        .bind(r.token_expires_at)
        .bind(&r.oauth_token_url)
        .bind(&r.oauth_client_id)
        .bind(r.base_url_override.filter(|u| !u.is_empty()))
        .bind(json!(r.extra_headers))
        .bind(r.proxy_url.filter(|u| !u.is_empty()))
        .bind(r.priority)
        .bind(r.is_active.unwrap_or(true))
        .execute(&s.db)
        .await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "connection.create", &id.to_string(), json!({"provider": p.id, "name": r.name})).await;
    Ok(Json(json!({"id": id})))
}

/// Mulai login akun ChatGPT.
pub async fn start_chatgpt(State(s): State<AppState>, a: Admin) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let (url, flow) = codex::start(&s, a.user_id);
    Ok(Json(json!({"url": url, "flow": flow})))
}

#[derive(Deserialize)]
pub struct FinishChatgpt {
    pub flow: String,
    /// Alamat callback yang ditempel pengguna.
    pub callback: String,
    #[serde(default)]
    pub name: String,
    /// Login ulang untuk koneksi yang sudah ada.
    pub connection_id: Option<Uuid>,
}

pub async fn finish_chatgpt(State(s): State<AppState>, a: Admin, Json(r): Json<FinishChatgpt>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    if let Some(id) = r.connection_id {
        let found: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM provider_connections WHERE id = $1 AND provider_id = $2").bind(id).bind(codex::PROVIDER).fetch_optional(&s.db).await?;
        found.ok_or_else(ApiError::not_found)?;
    }
    let t = codex::finish(&s, a.user_id, &r.flow, &r.callback).await?;
    let secret = s.crypto.encrypt(&t.access);
    let refresh = t.refresh.as_deref().map(|x| s.crypto.encrypt(x));
    let headers = t.account_id.map(|id| json!({codex::ACCOUNT_HEADER: id})).unwrap_or(json!({}));
    let name = [r.name.trim(), t.email.as_deref().unwrap_or("")].into_iter().find(|n| !n.is_empty()).unwrap_or("ChatGPT").to_string();
    let id = r.connection_id.unwrap_or_else(Uuid::new_v4);
    if r.connection_id.is_some() {
        sqlx::query("UPDATE provider_connections SET auth_type = 'oauth', secret_enc = $2, refresh_token_enc = $3, token_expires_at = $4, oauth_token_url = $5, oauth_client_id = $6, extra_headers = extra_headers || $7 WHERE id = $1")
            .bind(id)
            .bind(secret)
            .bind(refresh)
            .bind(t.expires_at)
            .bind(codex::token_url(&s))
            .bind(codex::CLIENT_ID)
            .bind(headers)
            .execute(&s.db)
            .await?;
        s.clear_cooldown(&id);
        crate::quota::forget(&id);
    } else {
        sqlx::query("INSERT INTO provider_connections (id, provider_id, name, auth_type, secret_enc, refresh_token_enc, token_expires_at, oauth_token_url, oauth_client_id, extra_headers) VALUES ($1,$2,$3,'oauth',$4,$5,$6,$7,$8,$9)")
            .bind(id)
            .bind(codex::PROVIDER)
            .bind(&name)
            .bind(secret)
            .bind(refresh)
            .bind(t.expires_at)
            .bind(codex::token_url(&s))
            .bind(codex::CLIENT_ID)
            .bind(headers)
            .execute(&s.db)
            .await?;
    }
    reload_rt(&s).await?;
    let action = if r.connection_id.is_some() { "connection.update" } else { "connection.create" };
    super::audit(&s, &a, action, &id.to_string(), json!({"provider": codex::PROVIDER, "name": name, "method": "chatgpt"})).await;
    Ok(Json(json!({"id": id, "name": name})))
}

/// Mulai login akun Claude Code. `port` = port dashboard yang sedang dibuka pengguna;
/// Anthropic mengirim browser ke `http://localhost:<port>/callback`.
pub async fn start_claude(State(s): State<AppState>, a: Admin, Query(q): Query<ClaudeStart>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let port = q.port.filter(|p| !p.is_empty()).unwrap_or_else(|| "3000".to_string());
    let (url, flow) = claude::start(&s, a.user_id, &port);
    Ok(Json(json!({"url": url, "flow": flow})))
}

#[derive(Deserialize)]
pub struct ClaudeStart {
    pub port: Option<String>,
}

#[derive(Deserialize)]
pub struct FinishClaude {
    pub flow: String,
    /// Alamat callback yang ditempel pengguna.
    pub callback: String,
    #[serde(default)]
    pub name: String,
    /// Login ulang untuk koneksi yang sudah ada.
    pub connection_id: Option<Uuid>,
}

pub async fn finish_claude(State(s): State<AppState>, a: Admin, Json(r): Json<FinishClaude>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    if let Some(id) = r.connection_id {
        let found: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM provider_connections WHERE id = $1 AND provider_id = $2").bind(id).bind(claude::PROVIDER).fetch_optional(&s.db).await?;
        found.ok_or_else(ApiError::not_found)?;
    }
    let t = claude::finish(&s, a.user_id, &r.flow, &r.callback).await?;
    let secret = s.crypto.encrypt(&t.access);
    let refresh = t.refresh.as_deref().map(|x| s.crypto.encrypt(x));
    let name = [r.name.trim(), t.email.as_deref().unwrap_or("")].into_iter().find(|n| !n.is_empty()).unwrap_or("Claude").to_string();
    let id = r.connection_id.unwrap_or_else(Uuid::new_v4);
    if r.connection_id.is_some() {
        sqlx::query("UPDATE provider_connections SET auth_type = 'oauth', secret_enc = $2, refresh_token_enc = $3, token_expires_at = $4, oauth_token_url = $5, oauth_client_id = $6 WHERE id = $1")
            .bind(id)
            .bind(secret)
            .bind(refresh)
            .bind(t.expires_at)
            .bind(claude::token_url(&s))
            .bind(claude::CLIENT_ID)
            .execute(&s.db)
            .await?;
        s.clear_cooldown(&id);
        crate::quota::forget(&id);
    } else {
        sqlx::query("INSERT INTO provider_connections (id, provider_id, name, auth_type, secret_enc, refresh_token_enc, token_expires_at, oauth_token_url, oauth_client_id) VALUES ($1,$2,$3,'oauth',$4,$5,$6,$7,$8)")
            .bind(id)
            .bind(claude::PROVIDER)
            .bind(&name)
            .bind(secret)
            .bind(refresh)
            .bind(t.expires_at)
            .bind(claude::token_url(&s))
            .bind(claude::CLIENT_ID)
            .execute(&s.db)
            .await?;
    }
    reload_rt(&s).await?;
    let action = if r.connection_id.is_some() { "connection.update" } else { "connection.create" };
    super::audit(&s, &a, action, &id.to_string(), json!({"provider": claude::PROVIDER, "name": name, "method": "claude"})).await;
    Ok(Json(json!({"id": id, "name": name})))
}

#[derive(Deserialize)]
pub struct ZedStart {
    /// Port callback lokal yang diminta Zed; default 58443.
    pub port: Option<u16>,
}

/// Mulai login akun Zed. Browser pengguna akan dialihkan ke `http://127.0.0.1:<port>/`
/// dengan access token terenkripsi RSA; pengguna menempel alamat itu di dashboard.
pub async fn start_zed(State(s): State<AppState>, a: Admin, body: Option<Json<ZedStart>>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let port = body.and_then(|b| b.0.port);
    let user = a.user_id;
    let st = s.clone();
    let (url, flow) = tokio::task::spawn_blocking(move || zed::start(&st, user, port)).await.map_err(|e| ApiError::bad(e.to_string()))??;
    Ok(Json(json!({"url": url, "flow": flow})))
}

#[derive(Deserialize)]
pub struct FinishZed {
    pub flow: String,
    /// Alamat callback yang ditempel pengguna (atau JSON-nya).
    pub callback: String,
    #[serde(default)]
    pub name: String,
    /// Login ulang untuk koneksi yang sudah ada.
    pub connection_id: Option<Uuid>,
}

pub async fn finish_zed(State(s): State<AppState>, a: Admin, Json(r): Json<FinishZed>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    if let Some(id) = r.connection_id {
        let found: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM provider_connections WHERE id = $1 AND provider_id = $2").bind(id).bind(zed::PROVIDER).fetch_optional(&s.db).await?;
        found.ok_or_else(ApiError::not_found)?;
    }
    let t = zed::finish(&s, a.user_id, &r.flow, &r.callback).await?;
    let secret = s.crypto.encrypt(&t.access);
    let name = [r.name.trim(), t.email.as_deref().unwrap_or(""), t.name.as_deref().unwrap_or("")].into_iter().find(|n| !n.is_empty()).unwrap_or("Zed").to_string();
    let metadata = zed::metadata_json(&t);
    let id = r.connection_id.unwrap_or_else(Uuid::new_v4);
    if r.connection_id.is_some() {
        sqlx::query("UPDATE provider_connections SET auth_type = 'oauth', secret_enc = $2, refresh_token_enc = NULL, token_expires_at = NULL, oauth_token_url = NULL, oauth_client_id = NULL, metadata = metadata || $3::jsonb WHERE id = $1")
            .bind(id)
            .bind(secret)
            .bind(metadata)
            .execute(&s.db)
            .await?;
        s.clear_cooldown(&id);
        crate::quota::forget(&id);
    } else {
        sqlx::query("INSERT INTO provider_connections (id, provider_id, name, auth_type, secret_enc, metadata, priority) VALUES ($1,$2,$3,'oauth',$4,$5,$6)")
            .bind(id)
            .bind(zed::PROVIDER)
            .bind(&name)
            .bind(secret)
            .bind(metadata)
            .bind(100)
            .execute(&s.db)
            .await?;
    }
    if let Some(c) = s.rt().connections.get(zed::PROVIDER).and_then(|list| list.iter().find(|c| c.id == id)).cloned() {
        zed::forget(&c);
    }
    reload_rt(&s).await?;
    if let Some(c) = s.rt().connections.get(zed::PROVIDER).and_then(|list| list.iter().find(|c| c.id == id)).cloned() {
        if let Err(e) = zed::sync_models(&s, &c).await {
            tracing::warn!(connection = %id, error = %e, "gagal mengambil daftar model Zed saat login");
        }
    }
    let action = if r.connection_id.is_some() { "connection.update" } else { "connection.create" };
    super::audit(&s, &a, action, &id.to_string(), json!({"provider": zed::PROVIDER, "name": name, "method": "zed"})).await;
    Ok(Json(json!({"id": id, "name": name})))
}

/// Ambil ulang daftar model Zed untuk satu koneksi.
pub async fn refresh_zed_models(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let conn = s.rt().connections.get(zed::PROVIDER).and_then(|list| list.iter().find(|c| c.id == id)).cloned().ok_or_else(ApiError::not_found)?;
    match zed::sync_models(&s, &conn).await {
        Ok(n) => {
            super::audit(&s, &a, "connection.zed_models", &id.to_string(), json!({"models": n})).await;
            Ok(Json(json!({"ok": true, "models": n})))
        }
        Err(e) => Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, e)),
    }
}

#[derive(Deserialize)]
pub struct UpdateConn {
    pub name: Option<String>,
    pub api_key: Option<String>,
    pub base_url_override: Option<String>,
    pub extra_headers: Option<HashMap<String, String>>,
    pub proxy_url: Option<String>,
    pub priority: Option<i32>,
    pub is_active: Option<bool>,
    /// Gabungan metadata provider (mis. katalog model Zed).
    pub metadata: Option<Value>,
}

pub async fn update_connection(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, Json(r): Json<UpdateConn>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("UPDATE provider_connections SET name = COALESCE($2, name), secret_enc = COALESCE($3, secret_enc), base_url_override = COALESCE($4, base_url_override), extra_headers = COALESCE($5, extra_headers), proxy_url = COALESCE($6, proxy_url), priority = COALESCE($7, priority), is_active = COALESCE($8, is_active), metadata = metadata || COALESCE($9, '{}'::jsonb) WHERE id = $1")
        .bind(id)
        .bind(&r.name)
        .bind(r.api_key.as_deref().filter(|k| !k.is_empty()).map(|k| s.crypto.encrypt(k)))
        .bind(&r.base_url_override)
        .bind(r.extra_headers.map(|h| json!(h)))
        .bind(&r.proxy_url)
        .bind(r.priority)
        .bind(r.is_active)
        .bind(&r.metadata)
        .execute(&s.db)
        .await?;
    s.clear_cooldown(&id);
    reload_rt(&s).await?;
    super::audit(&s, &a, "connection.update", &id.to_string(), json!({"rotated_secret": r.api_key.is_some()})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_connection(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM provider_connections WHERE id = $1").bind(id).execute(&s.db).await?;
    crate::quota::forget(&id);
    reload_rt(&s).await?;
    super::audit(&s, &a, "connection.delete", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct TestReq {
    pub model: Option<String>,
}

/// Uji koneksi dengan satu request chat kecil.
pub async fn test_connection(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, body: Option<Json<TestReq>>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let rt = s.rt();
    let conn = rt.connections.values().flatten().find(|c| c.id == id).cloned().ok_or_else(|| ApiError::bad("koneksi tidak aktif atau tidak ada"))?;
    let p = rt.catalog.get(&conn.provider_id).cloned().ok_or_else(ApiError::not_found)?;
    let model = body.and_then(|b| b.0.model).or_else(|| p.models.iter().find(|m| m.kind == "llm").map(|m| m.id.clone())).ok_or_else(|| ApiError::bad("isi field model untuk uji"))?;
    let fmt = p.wire_format();
    let oa = json!({"model": model, "max_tokens": 16, "messages": [{"role": "user", "content": "Reply with: ok"}]});
    let mut conn = s.ensure_fresh(&conn).await;
    let body_up = if p.id == zed::PROVIDER {
        conn.llm_token = Some(zed::llm_token(&s, &conn, false).await.map_err(ApiError::bad)?);
        oa.clone()
    } else {
        keiko_core::translate::translate_request(&keiko_core::Format::Openai, &fmt, oa).map_err(|e| ApiError::bad(e.to_string()))?
    };
    let t = executor::build(&p, Some(&conn), &model, body_up, false, &executor::ClientHints::default()).map_err(ApiError::bad)?;
    let start = Instant::now();
    let r = s.client_for(conn.proxy_url.as_deref()).post(&t.url).headers(t.headers).json(&t.body).send().await;
    let ms = start.elapsed().as_millis() as u64;
    Ok(Json(match r {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            let failed = if (200..300).contains(&status) {
                if p.id == zed::PROVIDER {
                    zed::collect(&zed::wire_for(&conn, &model).format(), &model, text.as_bytes()).err()
                } else {
                    executor::parse_body(text.as_bytes()).err()
                }
            } else {
                Some(text.clone())
            };
            json!({"ok": failed.is_none(), "status": status, "latency_ms": ms, "model": model, "body": failed.unwrap_or(text).chars().take(600).collect::<String>()})
        }
        Err(e) => json!({"ok": false, "status": 0, "latency_ms": ms, "error": e.to_string()}),
    }))
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct NodeRow {
    pub id: String,
    pub name: String,
    pub format: String,
    pub base_url: String,
    #[serde(default)]
    pub headers: Value,
}

pub async fn list_nodes(State(s): State<AppState>, _a: Admin) -> Result<Json<Vec<NodeRow>>, ApiError> {
    Ok(Json(sqlx::query_as::<_, NodeRow>("SELECT id, name, format, base_url, headers FROM provider_nodes ORDER BY id").fetch_all(&s.db).await?))
}

#[derive(Deserialize)]
pub struct NewNode {
    #[serde(flatten)]
    node: NodeRow,
    api_key: Option<String>,
}

#[derive(Deserialize)]
struct ModelPage {
    data: Vec<DiscoveredModel>,
    #[serde(default)]
    has_more: bool,
    last_id: Option<String>,
}

#[derive(Deserialize)]
struct DiscoveredModel {
    id: String,
    display_name: Option<String>,
}

async fn discover_models(base: &str, format: &keiko_core::Format, key: &str) -> Result<HashMap<String, String>, ApiError> {
    const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
    let endpoint = executor::endpoint_url(base, format, "", false);
    let suffix = if *format == keiko_core::Format::Claude { "/messages" } else { "/chat/completions" };
    let url = format!("{}/models", endpoint.strip_suffix(suffix).unwrap_or(&endpoint));
    // Never forward an API key (including x-api-key) to a redirect target.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|_| ApiError::bad("Could not create the provider discovery client."))?;
    let mut models = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut cursor = None::<String>;
    let mut remaining_bytes = 16 * 1024 * 1024;
    for _ in 0..100 {
        let mut request = client.get(&url);
        request = if *format == keiko_core::Format::Claude {
            request.header("x-api-key", key).header("anthropic-version", "2023-06-01")
        } else {
            request.bearer_auth(key)
        };
        if let Some(after) = cursor.as_deref() {
            request = request.query(&[("after_id", after)]);
        }
        let network = |_| ApiError::bad("The gateway could not read /models. Check the base URL and network access.");
        let mut response = request.send().await.map_err(network)?;
        if !response.status().is_success() {
            return Err(ApiError::bad(format!("/models returned HTTP {}. Check the API key and base URL.", response.status().as_u16())));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if chunk.len() > remaining_bytes.min(MAX_PAGE_BYTES - body.len()) {
                return Err(ApiError::bad("The /models response is too large to import."));
            }
            remaining_bytes -= chunk.len();
            body.extend_from_slice(&chunk);
        }
        let page: ModelPage = serde_json::from_slice(&body).map_err(|_| ApiError::bad("/models did not return a valid model list."))?;
        for model in page.data {
            if model.id.trim().is_empty() || model.id.contains('\0') {
                return Err(ApiError::bad("/models returned an invalid model ID."));
            }
            let name = model.display_name.unwrap_or_default().replace('\0', "");
            models.entry(model.id).or_insert(name);
        }
        if models.len() > 10_000 {
            return Err(ApiError::bad("The provider lists more than 10,000 models."));
        }
        if !page.has_more {
            return if models.is_empty() { Err(ApiError::bad("The provider returned no models.")) } else { Ok(models) };
        }
        cursor = Some(page.last_id.filter(|id| !id.is_empty() && seen.insert(id.clone())).ok_or_else(|| ApiError::bad("/models returned an invalid pagination cursor."))?);
    }
    Err(ApiError::bad("The provider returned more than 100 model pages."))
}

pub async fn create_node(State(s): State<AppState>, a: Admin, Json(req): Json<NewNode>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let mut r = req.node;
    let id = r.id.trim().to_lowercase();
    if id.is_empty() || id.contains('/') {
        return Err(ApiError::bad("prefix tidak boleh kosong atau berisi '/'"));
    }
    if s.rt().catalog.get(&id).map(|p| !p.custom).unwrap_or(false) {
        return Err(ApiError::bad("prefix sudah dipakai provider bawaan"));
    }
    let models = if let Some(key) = req.api_key.as_deref() {
        let key = key.trim();
        r.name = r.name.trim().to_owned();
        if key.is_empty() || r.name.is_empty() {
            return Err(ApiError::bad("Enter a provider name and API key."));
        }
        if !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return Err(ApiError::bad("Use only letters, numbers, hyphens or underscores in the prefix."));
        }
        if s.rt().catalog.get(&id).is_some() {
            return Err(ApiError::bad("That prefix is already in use."));
        }
        let format = match r.format.as_str() {
            "openai" => keiko_core::Format::Openai,
            "claude" => keiko_core::Format::Claude,
            _ => return Err(ApiError::bad("Model import supports OpenAI-compatible and Anthropic APIs.")),
        };
        let mut url = reqwest::Url::parse(r.base_url.trim()).map_err(|_| ApiError::bad("Enter a valid HTTP or HTTPS base URL."))?;
        if !matches!(url.scheme(), "http" | "https") || !url.has_host() || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(ApiError::bad("Use an HTTP or HTTPS base URL without credentials, query parameters or a fragment."));
        }
        let path = url.path().trim_end_matches('/');
        let path = path.strip_suffix("/models").unwrap_or(path);
        if path.is_empty() {
            url.set_path("/v1");
        } else if path != url.path() {
            let path = path.to_owned();
            url.set_path(&path);
        }
        r.base_url = url.into();
        let discovered = tokio::time::timeout(std::time::Duration::from_secs(30), discover_models(&r.base_url, &format, key))
            .await.map_err(|_| ApiError::bad("Fetching the provider's model list took too long."))??;
        Some((s.crypto.encrypt(key), discovered))
    } else {
        None
    };
    let mut tx = s.db.begin().await?;
    sqlx::query("INSERT INTO provider_nodes (id, name, format, base_url, headers) VALUES ($1,$2,$3,$4,$5)")
        .bind(&id)
        .bind(&r.name)
        .bind(&r.format)
        .bind(&r.base_url)
        .bind(if r.headers.is_null() { json!({}) } else { r.headers })
        .execute(&mut *tx)
        .await?;
    let mut imported = 0;
    if let Some((secret, models)) = models {
        let conn_id = Uuid::new_v4();
        sqlx::query("INSERT INTO provider_connections (id, provider_id, name, secret_enc) VALUES ($1,$2,$3,$4)")
            .bind(conn_id).bind(&id).bind(&r.name).bind(secret).execute(&mut *tx).await?;
        imported = models.len();
        let (ids, names): (Vec<_>, Vec<_>) = models.into_iter().unzip();
        sqlx::query("INSERT INTO custom_models (provider_id, model_id, display_name) SELECT $1, model_id, display_name FROM UNNEST($2::text[], $3::text[]) AS models(model_id, display_name) ON CONFLICT (provider_id, model_id) DO NOTHING")
            .bind(&id).bind(ids).bind(names).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "provider_node.create", &id, json!({"base_url": r.base_url, "format": r.format, "imported": imported})).await;
    Ok(Json(json!({"id": id, "imported": imported})))
}

pub async fn delete_node(State(s): State<AppState>, a: Admin, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM provider_nodes WHERE id = $1").bind(&id).execute(&s.db).await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "provider_node.delete", &id, json!({})).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct CustomModel {
    pub provider_id: String,
    pub model_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "llm")]
    pub kind: String,
    pub context_window: Option<i64>,
}

fn llm() -> String {
    "llm".into()
}

#[derive(Deserialize)]
pub struct NewCustomModel {
    #[serde(flatten)]
    pub model: CustomModel,
    pub input_price: Option<f64>,
    pub output_price: Option<f64>,
    pub cached_price: Option<f64>,
}

pub async fn list_custom_models(State(s): State<AppState>, _a: Admin) -> Result<Json<Vec<CustomModel>>, ApiError> {
    Ok(Json(sqlx::query_as::<_, CustomModel>("SELECT provider_id, model_id, display_name, kind, context_window FROM custom_models ORDER BY provider_id, model_id").fetch_all(&s.db).await?))
}

pub async fn create_custom_model(State(s): State<AppState>, a: Admin, Json(r): Json<NewCustomModel>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let m = &r.model;
    if s.rt().catalog.get(&m.provider_id).is_none() {
        return Err(ApiError::bad("provider tidak dikenal; buat provider node dulu untuk deployment sendiri"));
    }
    sqlx::query("INSERT INTO custom_models (provider_id, model_id, display_name, kind, context_window) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (provider_id, model_id) DO UPDATE SET display_name = EXCLUDED.display_name, kind = EXCLUDED.kind, context_window = EXCLUDED.context_window")
        .bind(&m.provider_id)
        .bind(&m.model_id)
        .bind(&m.display_name)
        .bind(&m.kind)
        .bind(m.context_window)
        .execute(&s.db)
        .await?;
    if r.input_price.is_some() || r.output_price.is_some() {
        sqlx::query("INSERT INTO pricing_overrides (provider_id, model_id, input, output, cached) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (provider_id, model_id) DO UPDATE SET input = EXCLUDED.input, output = EXCLUDED.output, cached = EXCLUDED.cached")
            .bind(&m.provider_id)
            .bind(&m.model_id)
            .bind(r.input_price.unwrap_or(0.0))
            .bind(r.output_price.unwrap_or(0.0))
            .bind(r.cached_price.unwrap_or(0.0))
            .execute(&s.db)
            .await?;
    }
    reload_rt(&s).await?;
    super::audit(&s, &a, "custom_model.upsert", &format!("{}/{}", m.provider_id, m.model_id), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_custom_model(State(s): State<AppState>, a: Admin, Path((p, m)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM custom_models WHERE provider_id = $1 AND model_id = $2").bind(&p).bind(&m).execute(&s.db).await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "custom_model.delete", &format!("{p}/{m}"), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn list_combos(State(s): State<AppState>, _a: Admin) -> Json<Value> {
    let rt = s.rt();
    let mut v: Vec<_> = rt.combos.values().cloned().collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    Json(json!(v))
}

#[derive(Deserialize)]
pub struct ComboReq {
    pub name: String,
    #[serde(default)]
    pub strategy: Strategy,
    pub models: Vec<String>,
    #[serde(default)]
    pub config: Value,
}

pub async fn upsert_combo(State(s): State<AppState>, a: Admin, Json(r): Json<ComboReq>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    if r.name.contains('/') || r.name.trim().is_empty() {
        return Err(ApiError::bad("nama combo tidak boleh kosong atau berisi '/'"));
    }
    if r.models.is_empty() {
        return Err(ApiError::bad("combo butuh minimal satu model"));
    }
    let mut map = s.rt().combo_members();
    map.insert(r.name.clone(), r.models.clone());
    if has_cycle(&r.name, &map) {
        return Err(ApiError::bad("Circular combo reference"));
    }
    let strategy = serde_json::to_value(r.strategy).ok().and_then(|v| v.as_str().map(|s| s.to_string())).unwrap_or_else(|| "fallback".into());
    sqlx::query("INSERT INTO combos (name, strategy, models, config) VALUES ($1,$2,$3,$4) ON CONFLICT (name) DO UPDATE SET strategy = EXCLUDED.strategy, models = EXCLUDED.models, config = EXCLUDED.config")
        .bind(&r.name)
        .bind(&strategy)
        .bind(&r.models)
        .bind(if r.config.is_null() { json!({}) } else { r.config.clone() })
        .execute(&s.db)
        .await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "combo.upsert", &r.name, json!({"strategy": strategy, "models": r.models})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_combo(State(s): State<AppState>, a: Admin, Path(name): Path<String>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM combos WHERE name = $1").bind(&name).execute(&s.db).await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "combo.delete", &name, json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn list_aliases(State(s): State<AppState>, _a: Admin) -> Json<Value> {
    Json(json!(s.rt().aliases))
}

pub async fn put_aliases(State(s): State<AppState>, a: Admin, Json(m): Json<HashMap<String, String>>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let mut tx = s.db.begin().await?;
    sqlx::query("DELETE FROM model_aliases").execute(&mut *tx).await?;
    for (k, v) in &m {
        sqlx::query("INSERT INTO model_aliases (alias, target) VALUES ($1,$2)").bind(k).bind(v).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "aliases.replace", "", json!({"count": m.len()})).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
pub struct PriceRow {
    pub provider_id: String,
    pub model_id: String,
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cached: f64,
    #[serde(default)]
    pub reasoning: f64,
    #[serde(default)]
    pub cache_creation: f64,
}

pub async fn list_pricing(State(s): State<AppState>, _a: Admin) -> Result<Json<Vec<PriceRow>>, ApiError> {
    Ok(Json(sqlx::query_as::<_, PriceRow>("SELECT provider_id, model_id, input, output, cached, reasoning, cache_creation FROM pricing_overrides ORDER BY provider_id, model_id").fetch_all(&s.db).await?))
}

pub async fn upsert_pricing(State(s): State<AppState>, a: Admin, Json(r): Json<PriceRow>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("INSERT INTO pricing_overrides (provider_id, model_id, input, output, cached, reasoning, cache_creation) VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (provider_id, model_id) DO UPDATE SET input = EXCLUDED.input, output = EXCLUDED.output, cached = EXCLUDED.cached, reasoning = EXCLUDED.reasoning, cache_creation = EXCLUDED.cache_creation")
        .bind(&r.provider_id)
        .bind(&r.model_id)
        .bind(r.input)
        .bind(r.output)
        .bind(r.cached)
        .bind(r.reasoning)
        .bind(r.cache_creation)
        .execute(&s.db)
        .await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "pricing.upsert", &format!("{}/{}", r.provider_id, r.model_id), json!({"input": r.input, "output": r.output})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_pricing(State(s): State<AppState>, a: Admin, Path((p, m)): Path<(String, String)>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM pricing_overrides WHERE provider_id = $1 AND model_id = $2").bind(&p).bind(&m).execute(&s.db).await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "pricing.delete", &format!("{p}/{m}"), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn list_disabled(State(s): State<AppState>, _a: Admin) -> Json<Value> {
    let rt = s.rt();
    Json(json!(rt.disabled.iter().map(|(p, m)| format!("{p}/{m}")).collect::<Vec<_>>()))
}

pub async fn put_disabled(State(s): State<AppState>, a: Admin, Json(list): Json<Vec<String>>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let mut tx = s.db.begin().await?;
    sqlx::query("DELETE FROM disabled_models").execute(&mut *tx).await?;
    for item in &list {
        if let Some((p, m)) = item.split_once('/') {
            sqlx::query("INSERT INTO disabled_models (provider_id, model_id) VALUES ($1,$2) ON CONFLICT DO NOTHING").bind(p).bind(m).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "disabled_models.replace", "", json!({"models": list})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn get_settings(State(s): State<AppState>, _a: Admin) -> Json<Settings> {
    Json(s.rt().settings.clone())
}

pub async fn put_settings(State(s): State<AppState>, a: Admin, Json(new): Json<Settings>) -> Result<Json<Settings>, ApiError> {
    a.require(Role::Admin)?;
    new.validate().map_err(ApiError::bad)?;
    sqlx::query("INSERT INTO settings (key, value) VALUES ('global', $1) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value").bind(json!(new)).execute(&s.db).await?;
    reload_rt(&s).await?;
    super::audit(&s, &a, "settings.update", "global", json!(new)).await;
    Ok(Json(s.rt().settings.clone()))
}
