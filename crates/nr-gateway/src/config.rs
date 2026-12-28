//! Konfigurasi dari variabel lingkungan.

use std::env;

#[derive(Debug, Clone)]
pub struct Config {
    /// Alamat bind gateway, default `0.0.0.0:20128` (port bawaan 9router).
    pub bind: String,
    pub database_url: String,
    /// Secret HS256 untuk JWT sesi dashboard.
    pub jwt_secret: String,
    /// Kunci induk AES-256-GCM untuk mengenkripsi kredensial provider dan MCP.
    pub master_key: String,
    /// Pepper untuk hash virtual key (padanan API_KEY_SECRET).
    pub key_pepper: String,
    pub initial_admin_email: String,
    pub initial_admin_password: String,
    pub otlp_endpoint: Option<String>,
    pub service_name: String,
    pub log_json: bool,
    pub dashboard_url: String,
    pub oidc_issuer: Option<String>,
    pub oidc_client_id: Option<String>,
    pub oidc_client_secret: Option<String>,
    pub oidc_redirect_url: Option<String>,
    pub max_body_bytes: usize,
    pub upstream_timeout_secs: u64,
    pub cors_origins: Vec<String>,
    /// Secret bersama dengan dashboard; tanpa ini `X-Forwarded-For` dari dashboard diabaikan.
    pub proxy_secret: Option<String>,
    /// Server OAuth OpenAI untuk login akun ChatGPT.
    pub openai_auth_url: String,
    /// Server Anthropic untuk login akun Claude Code.
    pub anthropic_auth_url: String,
    /// Alamat publik gateway untuk dokumen OpenAPI (`PUBLIC_GATEWAY_URL`).
    pub public_url: Option<String>,
}

fn var(k: &str, d: &str) -> String {
    env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string())
}

fn opt(k: &str) -> Option<String> {
    env::var(k).ok().filter(|v| !v.is_empty())
}

impl Config {
    pub fn from_env() -> Config {
        Config {
            bind: var("NR_BIND", &format!("0.0.0.0:{}", var("PORT", "20128"))),
            database_url: var("DATABASE_URL", "postgres://postgres:postgres@localhost:5432/ninerouter"),
            jwt_secret: var("JWT_SECRET", "change-me-jwt-secret"),
            master_key: var("NR_MASTER_KEY", "change-me-master-key"),
            key_pepper: var("API_KEY_SECRET", "change-me-api-key-secret"),
            initial_admin_email: var("INITIAL_ADMIN_EMAIL", "admin@localhost"),
            initial_admin_password: var("INITIAL_PASSWORD", "123456"),
            otlp_endpoint: opt("OTEL_EXPORTER_OTLP_ENDPOINT"),
            service_name: var("OTEL_SERVICE_NAME", "9router-rs-gateway"),
            log_json: var("NR_LOG_FORMAT", "text") == "json",
            dashboard_url: var("DASHBOARD_URL", "http://localhost:3000"),
            oidc_issuer: opt("OIDC_ISSUER"),
            oidc_client_id: opt("OIDC_CLIENT_ID"),
            oidc_client_secret: opt("OIDC_CLIENT_SECRET"),
            oidc_redirect_url: opt("OIDC_REDIRECT_URL"),
            max_body_bytes: var("NR_MAX_BODY_MB", "128").parse::<usize>().unwrap_or(128) * 1024 * 1024,
            upstream_timeout_secs: var("NR_UPSTREAM_TIMEOUT_SECS", "600").parse().unwrap_or(600),
            cors_origins: var("NR_CORS_ORIGINS", "http://localhost:3000").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            proxy_secret: opt("NR_PROXY_SECRET"),
            openai_auth_url: "https://auth.openai.com".into(),
            anthropic_auth_url: "https://api.anthropic.com".into(),
            public_url: opt("PUBLIC_GATEWAY_URL"),
        }
    }

    /// Konfigurasi untuk tes integrasi.
    pub fn for_tests(database_url: &str) -> Config {
        let mut c = Config::from_env();
        c.database_url = database_url.to_string();
        c.otlp_endpoint = None;
        c.jwt_secret = "test-jwt".into();
        c.master_key = "test-master".into();
        c.key_pepper = "test-pepper".into();
        c.initial_admin_email = "admin@test.local".into();
        c.initial_admin_password = "admin-pass-123".into();
        c
    }

    /// Peringatan untuk nilai default yang tidak aman.
    pub fn insecure_defaults(&self) -> Vec<&'static str> {
        let mut w = vec![];
        if self.jwt_secret.starts_with("change-me") {
            w.push("JWT_SECRET");
        }
        if self.master_key.starts_with("change-me") {
            w.push("NR_MASTER_KEY");
        }
        if self.key_pepper.starts_with("change-me") {
            w.push("API_KEY_SECRET");
        }
        if self.initial_admin_password == "123456" {
            w.push("INITIAL_PASSWORD");
        }
        w
    }
}
