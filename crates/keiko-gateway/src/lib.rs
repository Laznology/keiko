//! Keiko gateway: router AI multi-provider berbasis Tokio + Axum.

pub mod admin;
pub mod alerts;
pub mod auth;
pub mod budget;
pub mod claude;
pub mod codex;
pub mod config;
pub mod crypto;
pub mod executor;
pub mod fusion;
pub mod login_guard;
pub mod logs;
pub mod mcp;
pub mod openapi;
pub mod pipeline;
pub mod quota;
pub mod ratelimit;
pub mod routes_v1;
pub mod state;
pub mod systemone;
pub mod telemetry;
pub mod zed;

use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::limit::RequestBodyLimitLayer;

use crate::config::Config;
use crate::crypto::Crypto;
use crate::logs::LogSink;
use crate::mcp::McpManager;
use crate::state::{AppState, AppStateInner};

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Sambung ke database, jalankan migrasi, muat runtime, dan bootstrap owner.
pub async fn build_state(cfg: Config, prometheus: Option<metrics_exporter_prometheus::PrometheusHandle>) -> anyhow::Result<(AppState, tokio::task::JoinHandle<()>)> {
    let db = PgPoolOptions::new().max_connections(32).acquire_timeout(Duration::from_secs(10)).connect(&cfg.database_url).await?;
    MIGRATOR.run(&db).await?;
    let crypto = Crypto::new(&cfg.master_key, &cfg.key_pepper);
    let runtime = state::load_runtime(&db, &crypto).await?;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(cfg.upstream_timeout_secs)).connect_timeout(Duration::from_secs(15)).pool_idle_timeout(Duration::from_secs(90)).build()?;
    let (logs, log_task) = LogSink::spawn(db.clone());
    let st = Arc::new(AppStateInner {
        cfg,
        db,
        crypto,
        http,
        proxied: Default::default(),
        runtime: RwLock::new(Arc::new(runtime)),
        cooldowns: Default::default(),
        combo_rr: Default::default(),
        conn_rr: Default::default(),
        latency_ewma: Default::default(),
        rate: Default::default(),
        key_cache: Default::default(),
        logs,
        mcp: McpManager::default(),
        prometheus,
        started_at: Instant::now(),
    });
    st.mcp.reload(&st.db, &st.crypto).await?;
    admin::bootstrap(&st).await?;
    Ok((st, log_task))
}

async fn health() -> impl IntoResponse {
    Json(json!({"ok": true}))
}

async fn metrics_handler(axum::extract::State(s): axum::extract::State<AppState>) -> impl IntoResponse {
    match &s.prometheus {
        Some(h) => ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], h.render()).into_response(),
        None => (StatusCode::NOT_FOUND, "metrics recorder tidak aktif").into_response(),
    }
}

/// Router HTTP lengkap.
pub fn build_router(state: AppState) -> Router {
    use routes_v1 as v1;
    let origins: Vec<HeaderValue> = state.cfg.cors_origins.iter().filter_map(|o| o.parse().ok()).collect();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE, Method::OPTIONS])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
        .allow_credentials(true);
    let api = Router::new()
        .route("/v1/chat/completions", post(v1::chat_completions))
        .route("/chat/completions", post(v1::chat_completions))
        .route("/v1/messages", post(v1::messages))
        .route("/v1/messages/count_tokens", post(v1::count_tokens))
        .route("/v1/responses", post(v1::responses))
        .route("/v1/models", get(v1::list_models))
        .route("/v1/models/{*id}", get(v1::get_model))
        .route("/v1/embeddings", post(v1::embeddings))
        .route("/v1/images/generations", post(v1::images))
        .route("/v1/audio/speech", post(v1::speech))
        .route("/v1/moderations", post(v1::moderations))
        .route("/v1/systemone", post(v1::systemone))
        .route("/v1beta/models", get(v1::gemini_models))
        .route("/v1beta/models/{*rest}", post(v1::gemini))
        .route("/api/chat", post(v1::ollama_chat))
        .route("/v1/api/chat", post(v1::ollama_chat))
        .route("/api/tags", get(v1::ollama_tags))
        .route("/mcp", post(mcp::endpoint).get(mcp::endpoint_get))
        .route("/openapi.json", get(openapi::openai_json))
        .route("/openapi/openai.json", get(openapi::openai_json))
        .route("/openapi/anthropic.json", get(openapi::anthropic_json))
        .route("/health", get(health))
        .route("/api/health", get(health))
        .route("/metrics", get(metrics_handler))
        .nest("/admin/api", admin::router().layer(cors));
    api.layer(RequestBodyLimitLayer::new(state.cfg.max_body_bytes)).with_state(state)
}

/// Job latar: retensi log dan refresh token OAuth yang hampir kedaluwarsa.
pub fn spawn_background(state: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(300));
        loop {
            tick.tick().await;
            let days = state.rt().settings.log_retention_days;
            if days > 0 {
                if let Ok(n) = logs::purge_old(&state.db, days).await {
                    if n > 0 {
                        tracing::info!(deleted = n, "log lama dihapus");
                    }
                }
            }
            if let Err(e) = login_guard::purge(&state.db).await {
                tracing::warn!(error = %e, "pembersihan hitungan login gagal");
            }
            let soon = chrono::Utc::now() + chrono::Duration::minutes(10);
            let expiring: Vec<state::Connection> = state.rt().connections.values().flatten().filter(|c| c.auth_type == "oauth" && c.refresh_token.is_some() && c.token_expires_at.map(|t| t < soon).unwrap_or(false)).cloned().collect();
            for c in expiring {
                if let Err(e) = state.refresh_oauth(&c).await {
                    tracing::warn!(connection = %c.id, error = %e, "refresh token latar gagal");
                }
            }
        }
    });
}
