//! API admin untuk dashboard (`/admin/api/*`), dilindungi JWT sesi dan RBAC
//! (owner > admin > member > viewer).

pub mod auth;
pub mod import9r;
pub mod keys;
pub mod observe;
pub mod org;
pub mod playground;
pub mod tools;
pub mod providers;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post, put};
use axum::Router;
use serde_json::Value;
use uuid::Uuid;

use crate::auth::Admin;
use crate::crypto::hash_password;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/auth/login", post(auth::login))
        .route("/auth/me", get(auth::me))
        .route("/auth/change-password", post(auth::change_password))
        .route("/auth/oidc/config", get(auth::oidc_config))
        .route("/auth/oidc/login", get(auth::oidc_login))
        .route("/auth/oidc/callback", get(auth::oidc_callback))
        .route("/users", get(org::list_users).post(org::create_user))
        .route("/users/{id}", patch(org::update_user).delete(org::delete_user))
        .route("/users/{id}/reset-password", post(org::reset_password))
        .route("/users/{id}/unlock", post(org::unlock_user))
        .route("/teams", get(org::list_teams).post(org::create_team))
        .route("/teams/{id}", patch(org::update_team).delete(org::delete_team))
        .route("/teams/{id}/members", get(org::list_members).post(org::add_member))
        .route("/teams/{id}/members/{user_id}", delete(org::remove_member))
        .route("/projects", get(org::list_projects).post(org::create_project))
        .route("/projects/{id}", delete(org::delete_project))
        .route("/keys", get(keys::list_keys).post(keys::create_key))
        .route("/keys/{id}", patch(keys::update_key).delete(keys::delete_key))
        .route("/keys/{id}/revoke", post(keys::revoke_key))
        .route("/budgets", get(keys::list_budgets).post(keys::create_budget))
        .route("/budgets/{id}", patch(keys::update_budget).delete(keys::delete_budget))
        .route("/budgets/{id}/reset", post(keys::reset_budget))
        .route("/catalog/providers", get(providers::catalog_providers))
        .route("/catalog/models", get(providers::catalog_models))
        .route("/catalog/providers/{id}/state", put(providers::set_provider_state))
        .route("/connections", get(providers::list_connections).post(providers::create_connection))
        .route("/connections/chatgpt/start", post(providers::start_chatgpt))
        .route("/connections/chatgpt/finish", post(providers::finish_chatgpt))
        .route("/connections/claude/start", post(providers::start_claude))
        .route("/connections/claude/finish", post(providers::finish_claude))
        .route("/connections/zed/start", post(providers::start_zed))
        .route("/connections/zed/finish", post(providers::finish_zed))
        .route("/connections/{id}", patch(providers::update_connection).delete(providers::delete_connection))
        .route("/connections/{id}/test", post(providers::test_connection))
        .route("/connections/{id}/zed/refresh-models", post(providers::refresh_zed_models))
        .route("/import/9router/preview", post(import9r::preview).layer(DefaultBodyLimit::max(import9r::MAX_FILE_BYTES)))
        .route("/import/9router", post(import9r::import).layer(DefaultBodyLimit::max(import9r::MAX_FILE_BYTES + 1024 * 1024)))
        .route("/provider-nodes", get(providers::list_nodes).post(providers::create_node))
        .route("/provider-nodes/{id}", delete(providers::delete_node))
        .route("/custom-models", get(providers::list_custom_models).post(providers::create_custom_model))
        .route("/custom-models/{provider}/{model}", delete(providers::delete_custom_model))
        .route("/combos", get(providers::list_combos).post(providers::upsert_combo))
        .route("/combos/{name}", delete(providers::delete_combo))
        .route("/aliases", get(providers::list_aliases).put(providers::put_aliases))
        .route("/pricing", get(providers::list_pricing).post(providers::upsert_pricing))
        .route("/pricing/{provider}/{model}", delete(providers::delete_pricing))
        .route("/disabled-models", get(providers::list_disabled).put(providers::put_disabled))
        .route("/settings", get(providers::get_settings).put(providers::put_settings))
        .route("/logs", get(observe::list_logs))
        .route("/logs/{id}", get(observe::get_log))
        .route("/analytics/summary", get(observe::summary))
        .route("/analytics/timeseries", get(observe::timeseries))
        .route("/analytics/cooldowns", get(observe::cooldowns))
        .route("/quota", get(observe::quota))
        .route("/quota/{id}/refresh", post(observe::refresh_quota))
        .route("/mcp/servers", get(observe::list_mcp).post(observe::create_mcp))
        .route("/mcp/servers/{id}", patch(observe::update_mcp).delete(observe::delete_mcp))
        .route("/mcp/tools", get(observe::mcp_tools))
        .route("/mcp/logs", get(observe::mcp_logs))
        .route("/audit", get(observe::audit_logs))
        .route("/system", get(observe::system))
        .route("/settings/reload", put(providers::reload))
        .route("/tokens/count", post(tools::count_tokens))
        .route("/docs/openapi", get(crate::openapi::for_dashboard))
        .route("/playground/chat/completions", post(playground::chat))
        .route("/playground/messages", post(playground::messages))
        .route("/playground/embeddings", post(playground::embeddings))
        .route("/playground/images/generations", post(playground::images))
        .route("/playground/audio/speech", post(playground::speech))
        .route("/playground/moderations", post(playground::moderations))
        .route("/playground/systemone", post(playground::systemone))
}

/// Catat aksi admin ke audit log.
pub async fn audit(state: &AppState, who: &Admin, action: &str, target: &str, details: Value) {
    record(state, Some(who.user_id), action, target, details, who.ip.as_deref()).await;
}

/// Catat peristiwa yang belum tentu punya pengguna, misalnya login gagal.
pub async fn record(state: &AppState, actor: Option<Uuid>, action: &str, target: &str, details: Value, ip: Option<&str>) {
    let r = sqlx::query("INSERT INTO audit_logs (id, actor_user_id, action, target, details, ip) VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(Uuid::new_v4())
        .bind(actor)
        .bind(action)
        .bind(target)
        .bind(details)
        .bind(ip)
        .execute(&state.db)
        .await;
    if let Err(e) = r {
        tracing::error!(error = %e, action, "gagal menulis audit log");
    }
}

/// Buat organisasi dan owner pertama bila database masih kosong.
pub async fn bootstrap(state: &AppState) -> anyhow::Result<()> {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM users").fetch_one(&state.db).await?;
    if n > 0 {
        return Ok(());
    }
    let org = Uuid::new_v4();
    sqlx::query("INSERT INTO organizations (id, name) VALUES ($1, 'Default')").bind(org).execute(&state.db).await?;
    sqlx::query("INSERT INTO users (id, org_id, email, name, password_hash, role, must_change_password) VALUES ($1, $2, $3, 'Owner', $4, 'owner', true)")
        .bind(Uuid::new_v4())
        .bind(org)
        .bind(state.cfg.initial_admin_email.to_lowercase())
        .bind(hash_password(&state.cfg.initial_admin_password))
        .execute(&state.db)
        .await?;
    tracing::warn!(email = %state.cfg.initial_admin_email, "owner awal dibuat; ganti password setelah login pertama");
    Ok(())
}
