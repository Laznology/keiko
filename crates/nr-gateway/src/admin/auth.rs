//! Login password, profil, ganti password, dan SSO OpenID Connect (authorization code).

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

use crate::auth::{issue_jwt, Admin, ApiError, Role};
use crate::crypto::{hash_password, random_token, verify_password};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct LoginReq {
    pub email: String,
    pub password: String,
}

type LoginRow = (Uuid, Uuid, String, Option<String>, String, String, bool);

pub async fn login(State(s): State<AppState>, Json(r): Json<LoginReq>) -> Result<Json<Value>, ApiError> {
    let row: Option<LoginRow> = sqlx::query_as("SELECT id, org_id, role, password_hash, status, name, must_change_password FROM users WHERE email = $1")
        .bind(r.email.trim().to_lowercase())
        .fetch_optional(&s.db)
        .await?;
    let Some((id, org, role, hash, status, name, must_change)) = row else {
        tokio::time::sleep(Duration::from_millis(300)).await;
        return Err(ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "email atau password salah"));
    };
    if status != "active" || !hash.as_deref().map(|h| verify_password(&r.password, h)).unwrap_or(false) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        return Err(ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "email atau password salah"));
    }
    sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1").bind(id).execute(&s.db).await?;
    let token = issue_jwt(&s.cfg.jwt_secret, id, org, Role::parse(&role), 12);
    Ok(Json(json!({"token": token, "user": {"id": id, "email": r.email.to_lowercase(), "name": name, "role": role, "org_id": org, "must_change_password": must_change}})))
}

pub async fn me(State(s): State<AppState>, a: Admin) -> Result<Json<Value>, ApiError> {
    let (name, must_change, provider): (String, bool, String) = sqlx::query_as("SELECT name, must_change_password, auth_provider FROM users WHERE id = $1").bind(a.user_id).fetch_one(&s.db).await?;
    let warnings = if a.role >= Role::Admin { s.cfg.insecure_defaults() } else { vec![] };
    Ok(Json(json!({"id": a.user_id, "email": a.email, "name": name, "role": a.role.as_str(), "org_id": a.org_id, "must_change_password": must_change, "auth_provider": provider, "insecure_defaults": warnings})))
}

#[derive(Deserialize)]
pub struct ChangePw {
    pub current_password: String,
    pub new_password: String,
}

pub async fn change_password(State(s): State<AppState>, a: Admin, Json(r): Json<ChangePw>) -> Result<Json<Value>, ApiError> {
    if r.new_password.len() < 10 {
        return Err(ApiError::bad("password baru minimal 10 karakter"));
    }
    let (hash,): (Option<String>,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = $1").bind(a.user_id).fetch_one(&s.db).await?;
    if !hash.as_deref().map(|h| verify_password(&r.current_password, h)).unwrap_or(false) {
        return Err(ApiError::bad("password saat ini salah"));
    }
    sqlx::query("UPDATE users SET password_hash = $2, must_change_password = false WHERE id = $1").bind(a.user_id).bind(hash_password(&r.new_password)).execute(&s.db).await?;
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
pub async fn oidc_callback(State(s): State<AppState>, Query(q): Query<Callback>) -> Result<Response, ApiError> {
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
    let token = issue_jwt(&s.cfg.jwt_secret, id, org, Role::parse(&role), 12);
    Ok(Redirect::to(&format!("{}/login/callback#token={}", s.cfg.dashboard_url.trim_end_matches('/'), token)).into_response())
}
