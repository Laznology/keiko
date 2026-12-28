//! Autentikasi: virtual key untuk API `/v1` dan MCP, serta JWT sesi untuk API admin.

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

use keiko_core::pricing::glob_match;

use crate::state::AppState;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct VirtualKey {
    pub id: Uuid,
    pub org_id: Uuid,
    pub name: String,
    pub owner_user_id: Option<Uuid>,
    pub team_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub allowed_models: Vec<String>,
    pub blocked_models: Vec<String>,
    pub allowed_mcp_tools: Vec<String>,
    pub rpm_limit: Option<i32>,
    pub tpm_limit: Option<i32>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub status: String,
}

impl VirtualKey {
    /// Cek akses model. Pola glob dicocokkan ke nama yang diminta dan ke `provider/model`.
    pub fn allows_model(&self, requested: &str, provider: Option<&str>, model: Option<&str>) -> bool {
        let names: Vec<String> = std::iter::once(requested.to_string())
            .chain(match (provider, model) {
                (Some(p), Some(m)) => vec![format!("{p}/{m}"), m.to_string()],
                _ => vec![],
            })
            .collect();
        if self.blocked_models.iter().any(|p| names.iter().any(|n| glob_match(p, n))) {
            return false;
        }
        if self.allowed_models.is_empty() {
            return true;
        }
        self.allowed_models.iter().any(|p| names.iter().any(|n| glob_match(p, n)))
    }

    /// Cek akses tool MCP (`server__tool`). Daftar kosong berarti semua tool boleh.
    pub fn allows_tool(&self, full_name: &str) -> bool {
        self.allowed_mcp_tools.is_empty() || self.allowed_mcp_tools.iter().any(|p| glob_match(p, full_name))
    }
}

/// Ambil API key dari `Authorization: Bearer`, `x-api-key`, `x-goog-api-key` atau query `key`.
pub fn extract_api_key(h: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(v) = h.get("authorization").and_then(|v| v.to_str().ok()) {
        let t = v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")).unwrap_or(v).trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    for k in ["x-api-key", "x-goog-api-key"] {
        if let Some(v) = h.get(k).and_then(|v| v.to_str().ok()).filter(|s| !s.is_empty()) {
            return Some(v.trim().to_string());
        }
    }
    query.and_then(|q| url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "key").map(|(_, v)| v.to_string()))
}

#[derive(Debug)]
pub enum KeyError {
    Missing,
    Invalid,
    Revoked,
    Expired,
}

impl KeyError {
    pub fn message(&self) -> &'static str {
        match self {
            KeyError::Missing => "API key wajib diisi (Authorization: Bearer sk-9r-...)",
            KeyError::Invalid => "API key tidak valid",
            KeyError::Revoked => "API key sudah dicabut",
            KeyError::Expired => "API key sudah kedaluwarsa",
        }
    }
}

/// Validasi virtual key dengan cache 10 detik.
pub async fn authenticate_key(state: &AppState, raw: Option<String>) -> Result<Option<Arc<VirtualKey>>, KeyError> {
    let Some(raw) = raw else {
        return if state.rt().settings.require_api_key { Err(KeyError::Missing) } else { Ok(None) };
    };
    let hash = state.crypto.hash_key(&raw);
    if let Some(e) = state.key_cache.get(&hash) {
        if e.1.elapsed() < Duration::from_secs(10) {
            return check_key(e.0.clone()).map(Some);
        }
    }
    let row: Option<VirtualKey> = sqlx::query_as(
        "SELECT id, org_id, name, owner_user_id, team_id, project_id, allowed_models, blocked_models, allowed_mcp_tools, rpm_limit, tpm_limit, expires_at, status FROM virtual_keys WHERE key_hash = $1",
    )
    .bind(&hash)
    .fetch_optional(&state.db)
    .await
    .map_err(|_| KeyError::Invalid)?;
    let Some(k) = row else {
        return if state.rt().settings.require_api_key { Err(KeyError::Invalid) } else { Ok(None) };
    };
    let k = Arc::new(k);
    state.key_cache.insert(hash, (k.clone(), Instant::now()));
    let db = state.db.clone();
    let id = k.id;
    tokio::spawn(async move {
        let _ = sqlx::query("UPDATE virtual_keys SET last_used_at = now() WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '30 seconds')").bind(id).execute(&db).await;
    });
    check_key(k).map(Some)
}

fn check_key(k: Arc<VirtualKey>) -> Result<Arc<VirtualKey>, KeyError> {
    if k.status != "active" {
        return Err(KeyError::Revoked);
    }
    if let Some(e) = k.expires_at {
        if e < chrono::Utc::now() {
            return Err(KeyError::Expired);
        }
    }
    Ok(k)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer = 0,
    Member = 1,
    Admin = 2,
    Owner = 3,
}

impl Role {
    pub fn parse(s: &str) -> Role {
        match s {
            "owner" => Role::Owner,
            "admin" => Role::Admin,
            "member" => Role::Member,
            _ => Role::Viewer,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Member => "member",
            Role::Viewer => "viewer",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: Uuid,
    pub org: Uuid,
    pub role: String,
    pub exp: usize,
    pub iat: usize,
    /// Login lewat SSO: kewajiban ganti password tidak berlaku untuk sesi ini.
    #[serde(default)]
    pub sso: bool,
}

pub fn issue_jwt(secret: &str, user: Uuid, org: Uuid, role: Role, ttl_hours: i64, sso: bool) -> String {
    let now = chrono::Utc::now().timestamp() as usize;
    let c = Claims { sub: user, org, role: role.as_str().into(), iat: now, exp: now + (ttl_hours * 3600) as usize, sso };
    jsonwebtoken::encode(&jsonwebtoken::Header::default(), &c, &jsonwebtoken::EncodingKey::from_secret(secret.as_bytes())).expect("jwt")
}

/// Pengguna dashboard yang sudah login (extractor untuk API admin).
#[derive(Debug, Clone)]
pub struct Admin {
    pub user_id: Uuid,
    pub org_id: Uuid,
    pub role: Role,
    pub email: String,
    pub ip: Option<String>,
}

/// Sesi yang valid tetapi mungkin masih wajib ganti password. Hanya untuk profil
/// dan ganti password; endpoint lain memakai [`Admin`].
#[derive(Debug, Clone)]
pub struct Session {
    pub admin: Admin,
    pub must_change_password: bool,
}

impl Admin {
    pub fn require(&self, min: Role) -> Result<(), ApiError> {
        if self.role >= min { Ok(()) } else { Err(ApiError::forbidden("peran Anda tidak cukup untuk aksi ini")) }
    }
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    /// Kode stabil untuk klien yang menerjemahkan pesan.
    pub code: Option<&'static str>,
    pub retry_after: Option<i64>,
}

impl ApiError {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        ApiError { status, message: msg.into(), code: None, retry_after: None }
    }
    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }
    pub fn bad(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, msg)
    }
    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, msg)
    }
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "tidak ditemukan")
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "belum login atau sesi kedaluwarsa")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({"error": {"message": self.message}});
        if let Some(c) = self.code {
            body["error"]["code"] = json!(c);
        }
        let mut r = (self.status, Json(body)).into_response();
        if let Some(s) = self.retry_after {
            r.headers_mut().insert(axum::http::header::RETRY_AFTER, s.into());
        }
        r
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        if let sqlx::Error::Database(d) = &e {
            if d.is_unique_violation() {
                return ApiError::new(StatusCode::CONFLICT, "data dengan nama/kunci itu sudah ada");
            }
            if d.is_foreign_key_violation() {
                return ApiError::bad("referensi tidak valid");
            }
            if d.is_check_violation() {
                return ApiError::bad(format!("nilai tidak valid: {}", d.message()));
            }
        }
        tracing::error!(error = %e, "database error");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "kesalahan database")
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!(error = %e, "internal error");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

impl FromRequestParts<AppState> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|s| s.to_string())
            .or_else(|| {
                parts.headers.get("cookie").and_then(|v| v.to_str().ok()).and_then(|c| c.split(';').map(|p| p.trim()).find_map(|p| p.strip_prefix("keiko_session=").map(|s| s.to_string())))
            })
            .ok_or_else(ApiError::unauthorized)?;
        let data = jsonwebtoken::decode::<Claims>(&token, &jsonwebtoken::DecodingKey::from_secret(state.cfg.jwt_secret.as_bytes()), &jsonwebtoken::Validation::default()).map_err(|_| ApiError::unauthorized())?;
        let row: Option<(String, String, String, Uuid, bool)> = sqlx::query_as("SELECT role, status, email, org_id, must_change_password FROM users WHERE id = $1").bind(data.claims.sub).fetch_optional(&state.db).await?;
        let (role, status, email, org, must_change) = row.ok_or_else(ApiError::unauthorized)?;
        if status != "active" {
            return Err(ApiError::unauthorized());
        }
        let ip = parts.extensions.get::<ConnectInfo<SocketAddr>>().and_then(|c| crate::login_guard::client_ip(&state.cfg, &parts.headers, &c.0)).map(|ip| ip.to_string());
        Ok(Session { admin: Admin { user_id: data.claims.sub, org_id: org, role: Role::parse(&role), email, ip }, must_change_password: must_change && !data.claims.sso })
    }
}

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let s = Session::from_request_parts(parts, state).await?;
        if s.must_change_password {
            return Err(ApiError::forbidden("ganti password dulu sebelum melanjutkan").with_code("password_change_required"));
        }
        Ok(s.admin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(allowed: &[&str], blocked: &[&str]) -> VirtualKey {
        VirtualKey { id: Uuid::nil(), org_id: Uuid::nil(), name: "k".into(), owner_user_id: None, team_id: None, project_id: None, allowed_models: allowed.iter().map(|s| s.to_string()).collect(), blocked_models: blocked.iter().map(|s| s.to_string()).collect(), allowed_mcp_tools: vec!["github__*".into()], rpm_limit: None, tpm_limit: None, expires_at: None, status: "active".into() }
    }

    #[test]
    fn model_access() {
        let k = key(&["openai/*", "utama"], &["openai/gpt-4.5*"]);
        assert!(k.allows_model("utama", None, None));
        assert!(k.allows_model("gpt-4o", Some("openai"), Some("gpt-4o")));
        assert!(!k.allows_model("gpt-4.5-preview", Some("openai"), Some("gpt-4.5-preview")));
        assert!(!k.allows_model("claude-x", Some("anthropic"), Some("claude-x")));
        assert!(key(&[], &[]).allows_model("anything", None, None));
        assert!(k.allows_tool("github__create_issue"));
        assert!(!k.allows_tool("fs__write"));
    }

    #[test]
    fn extract_from_headers() {
        let mut h = HeaderMap::new();
        h.insert("x-api-key", "sk-9r-abc".parse().unwrap());
        assert_eq!(extract_api_key(&h, None).unwrap(), "sk-9r-abc");
        assert_eq!(extract_api_key(&HeaderMap::new(), Some("alt=sse&key=sk-9r-q")).unwrap(), "sk-9r-q");
    }

    #[test]
    fn roles_order() {
        assert!(Role::Owner > Role::Admin && Role::Admin > Role::Member && Role::Member > Role::Viewer);
    }
}
