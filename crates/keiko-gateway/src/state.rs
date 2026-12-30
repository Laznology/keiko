//! State aplikasi bersama: pool database, cache runtime (katalog, combo, koneksi),
//! cooldown akun, state round-robin, dan klien HTTP upstream.

use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

use keiko_core::catalog::{Catalog, ModelDef, ProviderDef};
use keiko_core::combo::{RoundRobinState, Strategy};
use keiko_core::errors::{backoff_ms, Action, Decision};
use keiko_core::pricing::{Price, PricingTable};

use crate::config::Config;
use crate::crypto::Crypto;
use crate::logs::LogSink;
use crate::mcp::McpManager;

/// Setting global yang bisa diubah dari dashboard (disimpan di tabel `settings`, key `global`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub require_api_key: bool,
    pub account_strategy: String,
    pub sticky_round_robin_limit: u32,
    pub combo_sticky_round_robin_limit: u32,
    pub token_saver_rtk: bool,
    pub caveman: bool,
    pub log_request_bodies: bool,
    pub log_response_bodies: bool,
    pub log_max_body_bytes: usize,
    pub log_retention_days: i64,
    pub alert_webhook_url: Option<String>,
    pub model_list_mode: String,
    pub oidc_auto_provision: bool,
    pub oidc_default_role: String,
    pub oidc_allowed_domains: Vec<String>,
    /// Jumlah gagal login per akun sebelum dikunci.
    pub login_max_attempts: i32,
    pub login_lockout_minutes: i32,
    pub password_min_length: i32,
    /// Berapa password lama yang tidak boleh dipakai ulang, di luar password saat ini.
    pub password_history: i32,
    /// Tiga warna sinyal dashboard (`#rrggbb`): trafik, aksi dan token, biaya.
    pub theme_signals: [String; 3],
}

impl Settings {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !matches!(self.account_strategy.as_str(), "fill-first" | "round-robin") {
            return Err("account_strategy harus fill-first atau round-robin");
        }
        if !(3..=20).contains(&self.login_max_attempts) {
            return Err("login_max_attempts harus 3 sampai 20");
        }
        if !(1..=1440).contains(&self.login_lockout_minutes) {
            return Err("login_lockout_minutes harus 1 sampai 1440");
        }
        if !(8..=128).contains(&self.password_min_length) {
            return Err("password_min_length harus 8 sampai 128");
        }
        if !(0..=24).contains(&self.password_history) {
            return Err("password_history harus 0 sampai 24");
        }
        if !self.theme_signals.iter().all(|c| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err("theme_signals harus tiga warna berformat #rrggbb");
        }
        Ok(())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            require_api_key: true,
            account_strategy: "fill-first".into(),
            sticky_round_robin_limit: 3,
            combo_sticky_round_robin_limit: 1,
            token_saver_rtk: true,
            caveman: false,
            log_request_bodies: true,
            log_response_bodies: true,
            log_max_body_bytes: 1024 * 1024,
            log_retention_days: 30,
            alert_webhook_url: None,
            model_list_mode: "connected".into(),
            oidc_auto_provision: true,
            oidc_default_role: "member".into(),
            oidc_allowed_domains: vec![],
            login_max_attempts: 5,
            login_lockout_minutes: 15,
            password_min_length: 12,
            password_history: 5,
            theme_signals: ["#22d3ee".into(), "#3b82f6".into(), "#ff8a5b".into()],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Connection {
    pub id: Uuid,
    pub provider_id: String,
    pub name: String,
    pub auth_type: String,
    #[serde(skip)]
    pub secret: Option<String>,
    #[serde(skip)]
    pub refresh_token: Option<String>,
    pub token_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub oauth_token_url: Option<String>,
    pub oauth_client_id: Option<String>,
    pub base_url_override: Option<String>,
    pub extra_headers: HashMap<String, String>,
    pub proxy_url: Option<String>,
    pub priority: i32,
    /// Data khusus provider yang dibaca saat request, misalnya katalog model live dan
    /// identitas akun Zed.
    #[serde(default)]
    pub metadata: serde_json::Value,
    /// LLM token Zed yang di-mint saat runtime (berumur 50 menit; tidak disimpan di DB).
    #[serde(skip)]
    pub llm_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComboDef {
    pub name: String,
    pub strategy: Strategy,
    pub models: Vec<String>,
    #[serde(default)]
    pub config: serde_json::Value,
}

/// Snapshot runtime yang dimuat ulang setelah perubahan admin.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    pub catalog: Catalog,
    pub pricing: PricingTable,
    pub aliases: HashMap<String, String>,
    pub combos: HashMap<String, ComboDef>,
    pub disabled: HashSet<(String, String)>,
    /// Pilihan admin per provider (`true` nyala, `false` mati). Provider tanpa pilihan
    /// mengikuti bawaan: nyala bila punya akun atau tidak butuh akun.
    pub provider_overrides: HashMap<String, bool>,
    pub settings: Settings,
    pub connections: HashMap<String, Vec<Connection>>,
}

impl Runtime {
    pub fn combo_names(&self) -> HashSet<String> {
        self.combos.keys().cloned().collect()
    }
    pub fn combo_members(&self) -> HashMap<String, Vec<String>> {
        self.combos.iter().map(|(k, v)| (k.clone(), v.models.clone())).collect()
    }
    /// Apakah provider dipakai. Pilihan admin menang; tanpa pilihan, provider nyala bila
    /// punya akun aktif atau tidak butuh akun, jadi provider kosong tidak ikut di daftar
    /// model. `id` boleh id kanonik atau aliasnya.
    pub fn provider_enabled(&self, id: &str) -> bool {
        let canonical = self.catalog.get(id).map(|p| p.id.as_str()).unwrap_or(id);
        self.provider_overrides.get(canonical).copied().unwrap_or_else(|| self.provider_has_access(canonical))
    }

    /// Nyala atau mati bila admin belum memilih.
    pub fn provider_has_access(&self, id: &str) -> bool {
        self.connections.get(id).is_some_and(|c| !c.is_empty()) || self.catalog.get(id).is_some_and(|p| p.auth_type == "none")
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Cooldown {
    pub until: Instant,
    pub level: u32,
    pub reason_status: u16,
}

pub struct AppStateInner {
    pub cfg: Config,
    pub db: PgPool,
    pub crypto: Crypto,
    pub http: reqwest::Client,
    pub proxied: DashMap<String, reqwest::Client>,
    pub runtime: RwLock<Arc<Runtime>>,
    pub cooldowns: DashMap<String, Cooldown>,
    pub combo_rr: DashMap<String, RoundRobinState>,
    pub conn_rr: DashMap<String, RoundRobinState>,
    pub latency_ewma: DashMap<String, f64>,
    pub rate: DashMap<Uuid, crate::ratelimit::Window>,
    pub key_cache: DashMap<String, (Arc<crate::auth::VirtualKey>, Instant)>,
    pub logs: LogSink,
    pub mcp: McpManager,
    pub prometheus: Option<metrics_exporter_prometheus::PrometheusHandle>,
    pub started_at: Instant,
}

pub type AppState = Arc<AppStateInner>;

#[derive(sqlx::FromRow)]
struct ConnRow {
    id: Uuid,
    provider_id: String,
    name: String,
    auth_type: String,
    secret_enc: Option<String>,
    refresh_token_enc: Option<String>,
    token_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    oauth_token_url: Option<String>,
    oauth_client_id: Option<String>,
    base_url_override: Option<String>,
    extra_headers: serde_json::Value,
    proxy_url: Option<String>,
    priority: i32,
    metadata: serde_json::Value,
}

#[derive(sqlx::FromRow)]
struct NodeRow {
    id: String,
    name: String,
    format: String,
    base_url: String,
    headers: serde_json::Value,
}

#[derive(sqlx::FromRow)]
struct CustomModelRow {
    provider_id: String,
    model_id: String,
    display_name: String,
    kind: String,
    context_window: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct PriceRow {
    provider_id: String,
    model_id: String,
    input: f64,
    output: f64,
    cached: f64,
    reasoning: f64,
    cache_creation: f64,
}

#[derive(sqlx::FromRow)]
struct ComboRow {
    name: String,
    strategy: String,
    models: Vec<String>,
    config: serde_json::Value,
}

fn json_map(v: &serde_json::Value) -> HashMap<String, String> {
    v.as_object()
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string()))).collect())
        .unwrap_or_default()
}

pub async fn load_settings(db: &PgPool) -> anyhow::Result<Settings> {
    let row: Option<(serde_json::Value,)> = sqlx::query_as("SELECT value FROM settings WHERE key = 'global'").fetch_optional(db).await?;
    Ok(row.and_then(|(v,)| serde_json::from_value(v).ok()).unwrap_or_default())
}

/// Bangun snapshot runtime dari database.
pub async fn load_runtime(db: &PgPool, crypto: &Crypto) -> anyhow::Result<Runtime> {
    let mut catalog = Catalog::embedded();
    let nodes: Vec<NodeRow> = sqlx::query_as("SELECT id, name, format, base_url, headers FROM provider_nodes").fetch_all(db).await?;
    for n in nodes {
        catalog.add_custom(ProviderDef {
            id: n.id.clone(),
            alias: None,
            aliases: vec![],
            name: n.name,
            website: None,
            color: None,
            category: "custom".into(),
            auth_type: "apikey".into(),
            priority: 0,
            has_free: false,
            base_url: Some(n.base_url),
            format: n.format,
            headers: json_map(&n.headers),
            service_kinds: vec!["llm".into()],
            models: vec![],
            custom: true,
        });
    }
    let cms: Vec<CustomModelRow> = sqlx::query_as("SELECT provider_id, model_id, display_name, kind, context_window FROM custom_models").fetch_all(db).await?;
    for m in cms {
        catalog.add_custom_model(&m.provider_id, ModelDef { name: if m.display_name.is_empty() { m.model_id.clone() } else { m.display_name }, id: m.model_id, kind: m.kind, context_window: m.context_window, custom: true, meta: None });
    }
    if let Some(models) = catalog.models_mut(crate::codex::PROVIDER) {
        for m in models.iter_mut() {
            if let Some(r) = m.meta.as_mut().and_then(|x| x.reasoning.as_mut()) {
                r.levels = crate::codex::accepted_levels(&m.id, &r.levels);
            }
        }
    }
    let mut pricing = PricingTable::embedded();
    let prices: Vec<PriceRow> = sqlx::query_as("SELECT provider_id, model_id, input, output, cached, reasoning, cache_creation FROM pricing_overrides").fetch_all(db).await?;
    for p in prices {
        pricing.overrides.insert((p.provider_id, p.model_id), Price { input: p.input, output: p.output, cached: p.cached, reasoning: p.reasoning, cache_creation: p.cache_creation });
    }
    let aliases: Vec<(String, String)> = sqlx::query_as("SELECT alias, target FROM model_aliases").fetch_all(db).await?;
    let combos: Vec<ComboRow> = sqlx::query_as("SELECT name, strategy, models, config FROM combos").fetch_all(db).await?;
    let disabled: Vec<(String, String)> = sqlx::query_as("SELECT provider_id, model_id FROM disabled_models").fetch_all(db).await?;
    let provider_state: Vec<(String, bool)> = sqlx::query_as("SELECT provider_id, enabled FROM provider_state").fetch_all(db).await?;
    let conns: Vec<ConnRow> = sqlx::query_as(
        "SELECT id, provider_id, name, auth_type, secret_enc, refresh_token_enc, token_expires_at, oauth_token_url, oauth_client_id, base_url_override, extra_headers, proxy_url, priority, metadata FROM provider_connections WHERE is_active ORDER BY priority ASC, created_at ASC",
    )
    .fetch_all(db)
    .await?;
    let mut connections: HashMap<String, Vec<Connection>> = HashMap::new();
    for c in conns {
        let provider = catalog.get(&c.provider_id).map(|p| p.id.clone()).unwrap_or(c.provider_id.clone());
        connections.entry(provider.clone()).or_default().push(Connection {
            id: c.id,
            provider_id: provider,
            name: c.name,
            auth_type: c.auth_type,
            secret: c.secret_enc.as_deref().and_then(|e| crypto.decrypt(e)),
            refresh_token: c.refresh_token_enc.as_deref().and_then(|e| crypto.decrypt(e)),
            token_expires_at: c.token_expires_at,
            oauth_token_url: c.oauth_token_url,
            oauth_client_id: c.oauth_client_id,
            base_url_override: c.base_url_override.filter(|u| !u.is_empty()),
            extra_headers: json_map(&c.extra_headers),
            proxy_url: c.proxy_url,
            priority: c.priority,
            metadata: c.metadata,
            llm_token: None,
        });
    }
    let provider_overrides: HashMap<String, bool> = provider_state.into_iter().map(|(p, on)| (catalog.get(&p).map(|d| d.id.clone()).unwrap_or(p), on)).collect();
    Ok(Runtime {
        catalog,
        pricing,
        aliases: aliases.into_iter().collect(),
        combos: combos
            .into_iter()
            .map(|c| (c.name.clone(), ComboDef { name: c.name, strategy: Strategy::parse(&c.strategy), models: c.models, config: c.config }))
            .collect(),
        disabled: disabled.into_iter().collect(),
        provider_overrides,
        settings: load_settings(db).await?,
        connections,
    })
}

impl AppStateInner {
    pub fn rt(&self) -> Arc<Runtime> {
        self.runtime.read().expect("runtime lock").clone()
    }

    pub async fn reload(&self) -> anyhow::Result<()> {
        let rt = load_runtime(&self.db, &self.crypto).await?;
        *self.runtime.write().expect("runtime lock") = Arc::new(rt);
        Ok(())
    }

    /// Klien HTTP untuk koneksi, memakai proxy per koneksi bila diisi.
    pub fn client_for(&self, proxy: Option<&str>) -> reqwest::Client {
        let Some(p) = proxy.filter(|p| !p.is_empty()) else { return self.http.clone() };
        if let Some(c) = self.proxied.get(p) {
            return c.clone();
        }
        let built = reqwest::Proxy::all(p)
            .ok()
            .and_then(|px| reqwest::Client::builder().proxy(px).timeout(Duration::from_secs(self.cfg.upstream_timeout_secs)).build().ok())
            .unwrap_or_else(|| self.http.clone());
        self.proxied.insert(p.to_string(), built.clone());
        built
    }

    fn cd_key(conn: &Uuid, model: Option<&str>) -> String {
        match model {
            Some(m) => format!("{conn}|{m}"),
            None => conn.to_string(),
        }
    }

    pub fn is_cooling(&self, conn: &Uuid, model: &str) -> bool {
        let now = Instant::now();
        [Self::cd_key(conn, None), Self::cd_key(conn, Some(model))].iter().any(|k| self.cooldowns.get(k).map(|c| c.until > now).unwrap_or(false))
    }

    /// Terapkan keputusan klasifikasi error ke cooldown akun.
    pub fn apply_cooldown(&self, conn: &Uuid, model: &str, d: &Decision, status: u16) -> Option<u64> {
        let key = if d.model_scoped { Self::cd_key(conn, Some(model)) } else { Self::cd_key(conn, None) };
        let prev_level = self.cooldowns.get(&key).map(|c| c.level).unwrap_or(0);
        let (ms, level) = match d.action {
            Action::RequestScoped => return None,
            Action::Backoff => {
                let l = if self.cooldowns.get(&key).is_some() { prev_level + 1 } else { 0 };
                (backoff_ms(l), l)
            }
            Action::Cooldown(ms) => (ms, prev_level),
        };
        self.cooldowns.insert(key, Cooldown { until: Instant::now() + Duration::from_millis(ms), level, reason_status: status });
        metrics::counter!("keiko_account_cooldowns_total", "status" => status.to_string()).increment(1);
        Some(ms)
    }

    /// Bersihkan level backoff setelah sukses.
    pub fn clear_cooldown(&self, conn: &Uuid) {
        self.cooldowns.remove(&conn.to_string());
    }

    pub fn record_latency(&self, model_key: &str, ms: f64) {
        let mut e = self.latency_ewma.entry(model_key.to_string()).or_insert(ms);
        *e = *e * 0.8 + ms * 0.2;
    }
}
