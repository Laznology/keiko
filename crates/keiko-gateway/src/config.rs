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
    /// Server cloud Zed untuk login dan request akun Zed.
    pub zed_base_url: String,
    /// Alamat publik gateway untuk dokumen OpenAPI (`PUBLIC_GATEWAY_URL`).
    pub public_url: Option<String>,
}

fn var(k: &str, d: &str) -> String {
    env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string())
}

fn opt(k: &str) -> Option<String> {
    env::var(k).ok().filter(|v| !v.is_empty())
}

/// Old variable names from before the rename to Keiko, with the names that replace them.
pub const RENAMED: &[(&str, &str)] = &[
    ("NR_BIND", "KEIKO_LISTEN"),
    ("NR_COOKIE_SECURE", "KEIKO_COOKIE_SECURE"),
    ("NR_CORS_ORIGINS", "KEIKO_CORS_ORIGINS"),
    ("NR_LOG_FORMAT", "KEIKO_LOG_FORMAT"),
    ("NR_MASTER_KEY", "KEIKO_MASTER_KEY"),
    ("NR_MAX_BODY_MB", "KEIKO_MAX_BODY_MB"),
    ("NR_PROXY_SECRET", "KEIKO_PROXY_SECRET"),
    ("NR_TRUST_PROXY", "KEIKO_TRUST_PROXY"),
    ("NR_UPSTREAM_TIMEOUT_SECS", "KEIKO_UPSTREAM_TIMEOUT_SECS"),
];

/// Old names that are still set, so the gateway can refuse to start on defaults while the
/// operator's real values sit under names it no longer reads.
pub fn old_names_in_use(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str)> {
    RENAMED.iter().copied().filter(|(old, _)| get(old).is_some_and(|v| !v.is_empty())).collect()
}

impl Config {
    pub fn from_env() -> Config {
        Config {
            bind: var("KEIKO_LISTEN", &format!("0.0.0.0:{}", var("PORT", "20128"))),
            database_url: var("DATABASE_URL", "postgres://postgres:postgres@localhost:5432/keiko"),
            jwt_secret: var("JWT_SECRET", "change-me-jwt-secret"),
            master_key: var("KEIKO_MASTER_KEY", "change-me-master-key"),
            key_pepper: var("API_KEY_SECRET", "change-me-api-key-secret"),
            initial_admin_email: var("INITIAL_ADMIN_EMAIL", "admin@localhost"),
            initial_admin_password: var("INITIAL_PASSWORD", "123456"),
            otlp_endpoint: opt("OTEL_EXPORTER_OTLP_ENDPOINT"),
            service_name: var("OTEL_SERVICE_NAME", "keiko-gateway"),
            log_json: var("KEIKO_LOG_FORMAT", "text") == "json",
            dashboard_url: var("DASHBOARD_URL", "http://localhost:3000"),
            oidc_issuer: opt("OIDC_ISSUER"),
            oidc_client_id: opt("OIDC_CLIENT_ID"),
            oidc_client_secret: opt("OIDC_CLIENT_SECRET"),
            oidc_redirect_url: opt("OIDC_REDIRECT_URL"),
            max_body_bytes: var("KEIKO_MAX_BODY_MB", "128").parse::<usize>().unwrap_or(128) * 1024 * 1024,
            upstream_timeout_secs: var("KEIKO_UPSTREAM_TIMEOUT_SECS", "600").parse().unwrap_or(600),
            cors_origins: var("KEIKO_CORS_ORIGINS", "http://localhost:3000").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            proxy_secret: opt("KEIKO_PROXY_SECRET"),
            openai_auth_url: "https://auth.openai.com".into(),
            anthropic_auth_url: "https://api.anthropic.com".into(),
            zed_base_url: var("KEIKO_ZED_BASE_URL", "https://cloud.zed.dev"),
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
            w.push("KEIKO_MASTER_KEY");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_names_are_reported_with_their_new_names() {
        let env = |k: &str| match k {
            "NR_MASTER_KEY" => Some("secret".to_string()),
            "NR_LOG_FORMAT" => Some(String::new()),
            _ => None,
        };
        assert_eq!(old_names_in_use(env), vec![("NR_MASTER_KEY", "KEIKO_MASTER_KEY")]);
        assert!(old_names_in_use(|_| None).is_empty());
    }
}
