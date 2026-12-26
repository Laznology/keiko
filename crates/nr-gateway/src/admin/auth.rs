//! Login password, profil, ganti password, dan SSO OpenID Connect (authorization code).

use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use uuid::Uuid;

use crate::auth::{issue_jwt, ApiError, Role, Session};
use crate::crypto::{hash_password_blocking, random_token, verify_password_blocking, DUMMY_HASH};
use crate::login_guard::{self, Attempt};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct LoginReq {
    pub email: String,
    pub password: String,
}

type LoginRow = (Uuid, Uuid, String, Option<String>, String, String, bool);

pub async fn login(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(r): Json<LoginReq>) -> Result<Json<Value>, ApiError> {
    let email = r.email.trim().to_lowercase();
    if email.is_empty() || email.len() > 320 {
        return Err(ApiError::bad("email tidak valid"));
    }
    let ip = login_guard::client_ip(&s.cfg, &headers, &peer);
    let ip_text = ip.map(|ip| ip.to_string());
    let ip_text = ip_text.as_deref();
    let settings = s.rt().settings.clone();
    let by_ip = match ip {
        Some(ip) => Some(Attempt::ip(&s.db, &settings, &ip).await?),
        None => None,
    };
    let by_email = Attempt::account(&s.db, &settings, login_guard::email_key(&email)).await?;

    let row: Option<LoginRow> = sqlx::query_as("SELECT id, org_id, role, password_hash, status, name, must_change_password FROM users WHERE email = $1").bind(&email).fetch_optional(&s.db).await?;
    let hash = row.as_ref().and_then(|u| u.3.as_deref()).unwrap_or(&DUMMY_HASH);
    let matches = verify_password_blocking(&r.password, hash).await;
    let actor = row.as_ref().map(|u| u.0);
    let Some((id, org, role, _, _, name, must_change)) = row.filter(|u| matches && u.3.is_some() && u.4 == "active") else {
        super::record(&s, actor, "auth.login_failed", &email, json!({}), ip_text).await;
        let ip_locked = match &by_ip {
            Some(a) => a.fail(&s.db).await?,
            None => false,
        };
        if by_email.fail(&s.db).await? {
            super::record(&s, actor, "auth.locked", &email, json!({"scope": "account", "minutes": settings.login_lockout_minutes}), ip_text).await;
        }
        if let (true, Some(t)) = (ip_locked, ip_text) {
            super::record(&s, None, "auth.locked", t, json!({"scope": "ip", "minutes": settings.login_lockout_minutes}), ip_text).await;
        }
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "email atau password salah").with_code("invalid_credentials"));
    };
    by_email.clear(&s.db).await?;
    if let Some(a) = &by_ip {
        a.release(&s.db).await?;
    }
    sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1").bind(id).execute(&s.db).await?;
    super::record(&s, Some(id), "auth.login", &email, json!({"method": "password"}), ip_text).await;
    let token = issue_jwt(&s.cfg.jwt_secret, id, org, Role::parse(&role), 12, false);
    Ok(Json(json!({"token": token, "user": {"id": id, "email": email, "name": name, "role": role, "org_id": org, "must_change_password": must_change}})))
}

pub async fn me(State(s): State<AppState>, Session { admin: a, must_change_password: must_change }: Session) -> Result<Json<Value>, ApiError> {
    let (name, provider): (String, String) = sqlx::query_as("SELECT name, auth_provider FROM users WHERE id = $1").bind(a.user_id).fetch_one(&s.db).await?;
    let warnings = if a.role >= Role::Admin { s.cfg.insecure_defaults() } else { vec![] };
    Ok(Json(json!({"id": a.user_id, "email": a.email, "name": name, "role": a.role.as_str(), "org_id": a.org_id, "must_change_password": must_change, "password_min_length": s.rt().settings.password_min_length, "auth_provider": provider, "insecure_defaults": warnings})))
}

#[derive(Deserialize)]
pub struct ChangePw {
    pub current_password: String,
    pub new_password: String,
}

pub async fn change_password(State(s): State<AppState>, Session { admin: a, .. }: Session, Json(r): Json<ChangePw>) -> Result<Json<Value>, ApiError> {
    let settings = s.rt().settings.clone();
    login_guard::check_policy(&settings, &a.email, &r.new_password)?;
    let attempt = Attempt::account(&s.db, &settings, login_guard::change_key(a.user_id)).await?;
    let (hash,): (Option<String>,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = $1").bind(a.user_id).fetch_one(&s.db).await?;
    if !verify_password_blocking(&r.current_password, hash.as_deref().unwrap_or(&DUMMY_HASH)).await {
        attempt.fail(&s.db).await?;
        return Err(ApiError::bad("password saat ini salah").with_code("password_wrong"));
    }
    attempt.clear(&s.db).await?;
    let new_hash = hash_password_blocking(&r.new_password).await;
    login_guard::set_password(&s.db, &settings, a.user_id, hash.as_deref(), new_hash, &r.new_password).await?;
    super::audit(&s, &a, "user.change_password", &a.user_id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn oidc_config(State(s): State<AppState>) -> Json<Value> {
    Json(json!({"enabled": s.cfg.oidc_issuer.is_some() && s.cfg.oidc_client_id.is_some()}))
}

async fn discovery(s: &AppState) -> Result<Value, ApiError> {
    let issuer = s.cfg.oidc_issuer.clone().ok_or_else(|| ApiError::bad("OIDC belum dikonfigurasi"))?;
    let url = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
    let v: Value = s.http.get(url).send().await.map_err(|e| ApiError::bad(e.to_string()))?.json().await.map_err(|e| ApiError::bad(e.to_string()))?;
    Ok(v)
}

/// Mulai login SSO: redirect ke authorization endpoint IdP.
pub async fn oidc_login(State(s): State<AppState>) -> Result<Response, ApiError> {
    let d = discovery(&s).await?;
    let auth = d.get("authorization_endpoint").and_then(|v| v.as_str()).ok_or_else(|| ApiError::bad("discovery tanpa authorization_endpoint"))?;
    let state_tok = random_token(16);
    sqlx::query("INSERT INTO settings (key, value) VALUES ($1, to_jsonb(now()::text)) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value").bind(format!("oidc_state:{state_tok}")).execute(&s.db).await?;
    let mut u = url::Url::parse(auth).map_err(|e| ApiError::bad(e.to_string()))?;
    u.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", s.cfg.oidc_client_id.as_deref().unwrap_or(""))
        .append_pair("redirect_uri", s.cfg.oidc_redirect_url.as_deref().unwrap_or(""))
        .append_pair("scope", "openid email profile")
        .append_pair("state", &state_tok);
    Ok(Redirect::to(u.as_str()).into_response())
}

#[derive(Deserialize)]
pub struct Callback {
    pub code: String,
    pub state: String,
}

/// Callback SSO: tukar code, ambil userinfo, provision pengguna, redirect ke dashboard dengan token.
pub async fn oidc_callback(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Query(q): Query<Callback>) -> Result<Response, ApiError> {
    let r = sqlx::query("DELETE FROM settings WHERE key = $1").bind(format!("oidc_state:{}", q.state)).execute(&s.db).await?;
    if r.rows_affected() == 0 {
        return Err(ApiError::bad("state OIDC tidak valid"));
    }
    let d = discovery(&s).await?;
    let token_url = d.get("token_endpoint").and_then(|v| v.as_str()).ok_or_else(|| ApiError::bad("discovery tanpa token_endpoint"))?;
    let userinfo_url = d.get("userinfo_endpoint").and_then(|v| v.as_str()).ok_or_else(|| ApiError::bad("discovery tanpa userinfo_endpoint"))?;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", q.code.as_str()),
        ("redirect_uri", s.cfg.oidc_redirect_url.as_deref().unwrap_or("")),
        ("client_id", s.cfg.oidc_client_id.as_deref().unwrap_or("")),
        ("client_secret", s.cfg.oidc_client_secret.as_deref().unwrap_or("")),
    ];
    let tok: Value = s.http.post(token_url).form(&form).send().await.map_err(|e| ApiError::bad(e.to_string()))?.json().await.map_err(|e| ApiError::bad(e.to_string()))?;
    let access = tok.get("access_token").and_then(|v| v.as_str()).ok_or_else(|| ApiError::bad("IdP tidak mengembalikan access_token"))?;
    let info: Value = s.http.get(userinfo_url).bearer_auth(access).send().await.map_err(|e| ApiError::bad(e.to_string()))?.json().await.map_err(|e| ApiError::bad(e.to_string()))?;
    let email = info.get("email").and_then(|v| v.as_str()).ok_or_else(|| ApiError::bad("userinfo tanpa email"))?.to_lowercase();
    let sub = info.get("sub").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = info.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let settings = s.rt().settings.clone();
    if !settings.oidc_allowed_domains.is_empty() && !settings.oidc_allowed_domains.iter().any(|d| email.ends_with(&format!("@{}", d.to_lowercase()))) {
        return Err(ApiError::forbidden("domain email tidak diizinkan"));
    }
    let row: Option<(Uuid, Uuid, String, String)> = sqlx::query_as("SELECT id, org_id, role, status FROM users WHERE email = $1").bind(&email).fetch_optional(&s.db).await?;
    let (id, org, role) = match row {
        Some((id, org, role, status)) => {
            if status != "active" {
                return Err(ApiError::forbidden("akun dinonaktifkan"));
            }
            sqlx::query("UPDATE users SET sso_subject = $2, last_login_at = now() WHERE id = $1").bind(id).bind(&sub).execute(&s.db).await?;
            (id, org, role)
        }
        None => {
            if !settings.oidc_auto_provision {
                return Err(ApiError::forbidden("pengguna belum terdaftar"));
            }
            let (org,): (Uuid,) = sqlx::query_as("SELECT id FROM organizations ORDER BY created_at LIMIT 1").fetch_one(&s.db).await?;
            let id = Uuid::new_v4();
            let role = Role::parse(&settings.oidc_default_role).min(Role::Admin);
            sqlx::query("INSERT INTO users (id, org_id, email, name, role, auth_provider, sso_subject, last_login_at) VALUES ($1,$2,$3,$4,$5,'oidc',$6, now())").bind(id).bind(org).bind(&email).bind(&name).bind(role.as_str()).bind(&sub).execute(&s.db).await?;
            (id, org, role.as_str().to_string())
        }
    };
    let ip = login_guard::client_ip(&s.cfg, &headers, &peer).map(|ip| ip.to_string());
    super::record(&s, Some(id), "auth.login", &email, json!({"method": "oidc"}), ip.as_deref()).await;
    let token = issue_jwt(&s.cfg.jwt_secret, id, org, Role::parse(&role), 12, true);
    Ok(Redirect::to(&format!("{}/login/callback#token={}", s.cfg.dashboard_url.trim_end_matches('/'), token)).into_response())
}
