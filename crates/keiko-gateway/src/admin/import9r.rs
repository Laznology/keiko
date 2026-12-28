//! Imports provider accounts from a 9router backup: the JSON file that 9router's Profile
//! page downloads with Download Backup, or an older `db.json` with the same keys.
//!
//! Only provider accounts come over, with the custom providers and proxies they use;
//! 9router's own client keys, combos, settings and prices stay behind. The file is read in
//! memory and never stored. Its contents are untrusted: secrets are never sent back or
//! written to the audit log, OAuth endpoints come from Keiko's own provider definitions,
//! and base URLs and proxies are checked before they are saved.

use axum::body::Bytes;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use axum::extract::State;
use axum::Json;
use chrono::{DateTime, TimeZone, Utc};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::auth::{Admin, ApiError, Role};
use crate::state::AppState;
use crate::{claude, codex};

/// Largest backup accepted. A 9router backup with hundreds of accounts is well under this.
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 5_000;
const NODE_PREFIXES: [&str; 3] = ["openai-compatible-", "anthropic-compatible-", "custom-embedding-"];
const RELAY_PROXIES: [&str; 4] = ["vercel", "cloudflare", "deno", "netlify"];
const MODEL_KINDS: [&str; 7] = ["llm", "embedding", "image", "tts", "stt", "video", "systemone"];
/// Settings 9router keeps beside an account that change where its requests go. An account
/// that has one Keiko can't map is left out rather than sent to the wrong place.
const ENDPOINT_SETTINGS: [(&str, &str); 9] = [
    ("region", "region"),
    ("accountId", "account ID"),
    ("azureEndpoint", "Azure endpoint"),
    ("apiVersion", "API version"),
    ("deployment", "deployment"),
    ("location", "location"),
    ("projectId", "project ID"),
    ("orgId", "organization ID"),
    ("profileArn", "profile ARN"),
];
/// Xiaomi token plan regions, from 9router's `xiaomi-tokenplan` registry entry.
const XIAOMI_TOKENPLAN_REGIONS: [(&str, &str); 3] = [
    ("sgp", "https://token-plan-sgp.xiaomimimo.com/v1/chat/completions"),
    ("cn", "https://token-plan-cn.xiaomimimo.com/v1/chat/completions"),
    ("ams", "https://token-plan-ams.xiaomimimo.com/v1/chat/completions"),
];

/// What the import would do with one account.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Can be imported.
    Ready,
    /// Brought over by an earlier import of the same account.
    AlreadyImported,
    /// Keiko already has this account, added another way.
    InKeiko,
    /// The same account appears earlier in the file.
    Repeated,
    /// Keiko can't use it; `reason` says why.
    Unsupported,
}

/// One account of the backup, as the preview shows it. Holds no secret.
#[derive(Serialize, Debug)]
pub struct Item {
    pub key: String,
    pub provider: String,
    pub provider_name: String,
    pub keiko_provider: Option<String>,
    pub name: String,
    pub kind: &'static str,
    pub status: Status,
    pub reason: Option<String>,
    pub notes: Vec<String>,
    #[serde(skip)]
    conn: Option<NewConn>,
}

#[derive(Debug, Clone)]
struct NewConn {
    provider_id: String,
    name: String,
    auth_type: &'static str,
    secret: Option<String>,
    refresh: Option<String>,
    expires: Option<DateTime<Utc>>,
    token_url: Option<String>,
    client_id: Option<&'static str>,
    base_url: Option<String>,
    headers: Value,
    proxy: Option<String>,
    priority: i32,
    active: bool,
    import_ref: Option<String>,
    node: Option<String>,
}

#[derive(Debug, Clone)]
struct NodePlan {
    id: String,
    name: String,
    format: &'static str,
    base_url: String,
    models: Vec<(String, String, String)>,
}

/// The whole preview: every account, and the custom providers that importing them would add.
#[derive(Debug)]
pub struct Plan {
    pub items: Vec<Item>,
    nodes: HashMap<String, NodePlan>,
}

#[derive(Default)]
struct Existing {
    refs: HashSet<String>,
    accounts: HashMap<String, Vec<Known>>,
}

struct Known {
    name: String,
    secret: Option<String>,
    refresh: Option<String>,
    account: Option<String>,
    person: Option<String>,
}

fn bad_file() -> ApiError {
    ApiError::bad("This doesn't look like a 9router backup. In 9router, open Profile and choose Download Backup, then pick that file.")
}

fn text<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    m.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// A display name from the file: no control characters, at most 120 characters.
fn label(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(120).collect::<String>().trim().to_string()
}

/// An HTTP or HTTPS address without credentials or a fragment, without its trailing slash.
fn web_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return None;
    }
    Some(url.as_str().trim_end_matches('/').to_string())
}

/// A proxy address the HTTP client accepts. Proxy credentials may be part of it.
fn proxy_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") || !url.has_host() || reqwest::Proxy::all(url.as_str()).is_err() {
        return None;
    }
    Some(url.as_str().to_string())
}

/// 9router writes expiry as an ISO time; older entries use milliseconds or seconds.
fn when(v: Option<&Value>) -> Option<DateTime<Utc>> {
    match v? {
        Value::String(s) => DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.with_timezone(&Utc)),
        Value::Number(n) => {
            let n = n.as_i64()?;
            if n > 1_000_000_000_000 { Utc.timestamp_millis_opt(n).single() } else { Utc.timestamp_opt(n, 0).single() }
        }
        _ => None,
    }
}

/// The proxy an account uses in 9router: a proxy pool first, then the older per-account proxy.
fn account_proxy(psd: Option<&Map<String, Value>>, pools: &HashMap<&str, &Map<String, Value>>) -> Result<Option<String>, String> {
    let Some(psd) = psd else { return Ok(None) };
    if let Some(id) = text(psd, "proxyPoolId").filter(|id| *id != "__none__") {
        let pool = pools.get(id).ok_or("Its proxy pool isn't in the file.")?;
        let strict = pool.get("strictProxy").and_then(Value::as_bool) == Some(true);
        let active = pool.get("isActive").and_then(Value::as_bool) != Some(false);
        if let Some(kind) = text(pool, "type").filter(|t| RELAY_PROXIES.contains(t)) {
            return Err(format!("It uses a {kind} relay as its proxy, which Keiko doesn't support."));
        }
        match text(pool, "proxyUrl").filter(|_| active) {
            Some(url) => return proxy_url(url).map(Some).ok_or_else(|| "Its proxy address isn't one Keiko can use.".to_string()),
            None if strict => return Err("Its proxy pool is off or empty, and 9router only lets it connect through that proxy.".into()),
            None => {}
        }
    }
    if psd.get("connectionProxyEnabled").and_then(Value::as_bool) == Some(true) {
        if let Some(url) = text(psd, "connectionProxyUrl") {
            return proxy_url(url).map(Some).ok_or_else(|| "Its proxy address isn't one Keiko can use.".to_string());
        }
    }
    Ok(None)
}

fn account_id(raw: Option<&str>) -> Option<String> {
    raw.filter(|id| id.len() <= 100 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).map(str::to_string)
}

/// Who a ChatGPT sign-in belongs to. `chatgpt_account_id` names the workspace, which every
/// member of a Team or Business plan shares, so the person comes from the user id in the
/// token, or the email. The claims are read without checking the signature: they only tell
/// two accounts apart and grant nothing.
fn chatgpt_person(token: Option<&str>) -> Option<String> {
    let claims: Value = token?.split('.').nth(1).and_then(|p| URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok())?;
    let auth = &claims["https://api.openai.com/auth"];
    let person = [&auth["chatgpt_user_id"], &auth["user_id"], &claims["https://api.openai.com/profile"]["email"], &claims["email"]]
        .into_iter()
        .find_map(|v| v.as_str().map(str::trim).filter(|v| !v.is_empty()))
        .map(str::to_lowercase);
    person
}

/// The first endpoint setting in an account's 9router data, with its readable name.
fn endpoint_setting(psd: Option<&Map<String, Value>>) -> Option<(&'static str, &str)> {
    let psd = psd?;
    ENDPOINT_SETTINGS.iter().find_map(|(key, name)| text(psd, key).map(|v| (*name, v)))
}

/// Reads the backup and decides, account by account, what an import would do.
fn plan(s: &AppState, file: &Value, existing: &Existing) -> Result<Plan, ApiError> {
    let rt = s.rt();
    let obj = file.as_object().ok_or_else(bad_file)?;
    let conns = obj.get("providerConnections").and_then(Value::as_array).ok_or_else(bad_file)?;
    if conns.len() > MAX_ENTRIES {
        return Err(ApiError::bad(format!("The file has more than {MAX_ENTRIES} provider accounts.")));
    }
    let list = |key: &str| obj.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_object).collect::<Vec<_>>()).unwrap_or_default();
    let nodes_src = list("providerNodes");
    let nodes_by_id: HashMap<&str, &Map<String, Value>> = nodes_src.iter().filter_map(|n| Some((text(n, "id")?, *n))).collect();
    let pools_src = list("proxyPools");
    let pools: HashMap<&str, &Map<String, Value>> = pools_src.iter().filter_map(|p| Some((text(p, "id")?, *p))).collect();
    let custom_models = list("customModels");

    let mut nodes: HashMap<String, NodePlan> = HashMap::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut items = Vec::with_capacity(conns.len());

    for (i, raw) in conns.iter().enumerate() {
        let mut item = Item { key: format!("c{i}"), provider: String::new(), provider_name: String::new(), keiko_provider: None, name: String::new(), kind: "other", status: Status::Unsupported, reason: None, notes: Vec::new(), conn: None };
        let Some(c) = raw.as_object() else {
            item.reason = Some("This entry can't be read.".into());
            items.push(item);
            continue;
        };
        let source = text(c, "provider").unwrap_or("");
        let psd = c.get("providerSpecificData").and_then(Value::as_object);
        item.provider = label(source);
        item.kind = match text(c, "authType").unwrap_or("oauth") {
            "apikey" | "api_key" => "api_key",
            "oauth" => "sign_in",
            "none" => "no_key",
            "cookie" => "cookie",
            "access_token" => "access_token",
            _ => "other",
        };
        let unsupported = |mut item: Item, why: String| {
            item.status = Status::Unsupported;
            item.reason = Some(why);
            item
        };

        let mut new_node = None;
        let (keiko_id, provider_name, keiko_custom) = if NODE_PREFIXES.iter().any(|p| source.starts_with(p)) {
            let Some(node) = nodes_by_id.get(source) else {
                item.name = label(text(c, "name").or(text(c, "email")).unwrap_or("Custom provider"));
                items.push(unsupported(item, "Its custom provider isn't in the file.".into()));
                continue;
            };
            let node_name = label(text(node, "name").unwrap_or("Custom provider"));
            item.provider_name = node_name.clone();
            item.name = label(text(c, "name").or(text(c, "email")).unwrap_or(&node_name));
            let prefix = text(node, "prefix").unwrap_or("").to_lowercase();
            if prefix.is_empty() || prefix.len() > 64 || !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                items.push(unsupported(item, "Its custom provider has no prefix Keiko can use.".into()));
                continue;
            }
            item.provider = prefix.clone();
            let format = match (text(node, "type").unwrap_or(""), text(node, "apiType").unwrap_or("chat")) {
                ("openai-compatible", "responses") => "openai-responses",
                ("anthropic-compatible", _) => "claude",
                _ => "openai",
            };
            let Some(base_url) = text(node, "baseUrl").and_then(web_url) else {
                items.push(unsupported(item, "Its custom provider's base URL isn't a usable web address.".into()));
                continue;
            };
            match rt.catalog.get(&prefix) {
                Some(p) if p.custom && p.base_url.as_deref().map(|u| u.trim_end_matches('/')) == Some(base_url.as_str()) => {}
                Some(_) => {
                    items.push(unsupported(item, format!("Keiko already has a provider called {prefix}.")));
                    continue;
                }
                None => match nodes.get(&prefix) {
                    Some(n) if n.base_url != base_url => {
                        items.push(unsupported(item, format!("Another custom provider in the file also uses the prefix {prefix}.")));
                        continue;
                    }
                    Some(_) => new_node = Some(prefix.clone()),
                    None => {
                        let node_id = text(node, "id").unwrap_or("");
                        let models = custom_models
                            .iter()
                            .filter(|m| matches!(text(m, "providerAlias"), Some(a) if a == prefix || a == node_id))
                            .filter_map(|m| {
                                let id = text(m, "id").filter(|id| id.len() <= 200 && !id.contains('\0'))?;
                                let kind = text(m, "type").filter(|k| MODEL_KINDS.contains(k)).unwrap_or("llm");
                                Some((id.to_string(), label(text(m, "name").unwrap_or("")), kind.to_string()))
                            })
                            .collect();
                        nodes.insert(prefix.clone(), NodePlan { id: prefix.clone(), name: node_name.clone(), format, base_url, models });
                        new_node = Some(prefix.clone());
                    }
                },
            }
            (prefix, node_name, true)
        } else {
            let Some(p) = rt.catalog.get(source) else {
                item.provider_name = item.provider.clone();
                item.name = label(text(c, "name").or(text(c, "email")).unwrap_or(source));
                items.push(unsupported(item, "Keiko doesn't have this provider.".into()));
                continue;
            };
            item.provider_name = p.name.clone();
            item.name = label(text(c, "name").or(text(c, "email")).unwrap_or(&p.name));
            if !p.is_supported() {
                items.push(unsupported(item, "Keiko can't send requests to this provider yet.".into()));
                continue;
            }
            (p.id.clone(), p.name.clone(), p.custom)
        };
        item.keiko_provider = Some(keiko_id.clone());
        if item.name.is_empty() {
            item.name = provider_name.clone();
        }

        let mut conn = NewConn {
            provider_id: keiko_id.clone(),
            name: item.name.clone(),
            auth_type: "apikey",
            secret: None,
            refresh: None,
            expires: None,
            token_url: None,
            client_id: None,
            base_url: None,
            headers: json!({}),
            proxy: None,
            priority: c.get("priority").and_then(Value::as_i64).filter(|p| (0..=10_000).contains(p)).map(|p| p as i32).unwrap_or(100),
            active: c.get("isActive").and_then(Value::as_bool) != Some(false),
            import_ref: text(c, "id").filter(|id| id.len() <= 200).map(|id| format!("9router:{id}")),
            node: new_node.clone(),
        };
        let mut person: Option<String> = None;
        match item.kind {
            "api_key" => match text(c, "apiKey") {
                Some(k) => conn.secret = Some(k.to_string()),
                None => {
                    items.push(unsupported(item, "The file has no API key for it.".into()));
                    continue;
                }
            },
            "no_key" => conn.auth_type = "none",
            "sign_in" if keiko_id == codex::PROVIDER || keiko_id == claude::PROVIDER => {
                conn.auth_type = "oauth";
                conn.secret = text(c, "accessToken").map(str::to_string);
                conn.refresh = text(c, "refreshToken").map(str::to_string);
                conn.expires = when(c.get("expiresAt"));
                if conn.secret.is_none() && conn.refresh.is_none() {
                    items.push(unsupported(item, "The file has no sign-in for it.".into()));
                    continue;
                }
                if conn.refresh.is_none() {
                    if conn.expires.map(|t| t <= Utc::now()).unwrap_or(false) {
                        items.push(unsupported(item, "Its sign-in has expired and the file has no way to renew it.".into()));
                        continue;
                    }
                    item.notes.push("The file has no renewal token, so it stops working when this sign-in expires.".into());
                }
                if keiko_id == codex::PROVIDER {
                    conn.token_url = Some(codex::token_url(s));
                    conn.client_id = Some(codex::CLIENT_ID);
                    let workspace = psd.and_then(|p| text(p, "workspaceId").or(text(p, "chatgptAccountId")).or(text(p, "accountId")));
                    if let Some(id) = account_id(workspace) {
                        conn.headers = json!({ codex::ACCOUNT_HEADER: id });
                    }
                    person = chatgpt_person(text(c, "idToken")).or_else(|| chatgpt_person(conn.secret.as_deref())).or_else(|| text(c, "email").map(str::to_lowercase));
                } else {
                    conn.token_url = Some(claude::token_url(s));
                    conn.client_id = Some(claude::CLIENT_ID);
                }
            }
            "sign_in" => {
                items.push(unsupported(item, "Keiko can't keep this provider's sign-in yet.".into()));
                continue;
            }
            "cookie" => {
                items.push(unsupported(item, "Keiko doesn't support accounts that sign in with browser cookies.".into()));
                continue;
            }
            "access_token" => {
                items.push(unsupported(item, "Keiko doesn't support accounts with a pasted access token yet.".into()));
                continue;
            }
            _ => {
                items.push(unsupported(item, "Keiko doesn't know this account type.".into()));
                continue;
            }
        }
        if !keiko_custom {
            if let Some(raw) = psd.and_then(|p| text(p, "baseUrl")) {
                match web_url(raw) {
                    Some(u) => {
                        conn.base_url = Some(u);
                        item.notes.push("Uses its own base URL from 9router.".into());
                    }
                    None => {
                        items.push(unsupported(item, "Its base URL isn't a usable web address.".into()));
                        continue;
                    }
                }
            }
        }
        if conn.auth_type != "oauth" {
            if let Some((name, value)) = endpoint_setting(psd) {
                let region = XIAOMI_TOKENPLAN_REGIONS.iter().find(|(r, _)| *r == value);
                match (keiko_id.as_str(), name, region) {
                    ("xiaomi-tokenplan", "region", Some((_, url))) => {
                        if conn.base_url.is_none() {
                            conn.base_url = Some(url.to_string());
                        }
                        item.notes.push(format!("Uses the {value} region."));
                    }
                    _ => {
                        items.push(unsupported(item, format!("It uses a {name} setting from 9router that Keiko can't carry over yet.")));
                        continue;
                    }
                }
            }
        }
        match account_proxy(psd, &pools) {
            Ok(Some(p)) => {
                conn.proxy = Some(p);
                item.notes.push("Connects through its proxy from 9router.".into());
            }
            Ok(None) => {}
            Err(why) => {
                items.push(unsupported(item, why));
                continue;
            }
        }

        let account = conn.headers.get(codex::ACCOUNT_HEADER).and_then(Value::as_str);
        let identity = conn.secret.clone().or(conn.refresh.clone()).or_else(|| Some(format!("account:{}:{}", account?, person.as_deref()?))).unwrap_or_else(|| "no-key".into());
        let known = existing.accounts.get(&keiko_id).and_then(|list| {
            list.iter().find(|k| match conn.auth_type {
                "none" => k.secret.is_none() && k.refresh.is_none(),
                _ => {
                    let same_person = account.is_some() && k.account.as_deref() == account && person.is_some() && k.person == person;
                    (conn.secret.is_some() && k.secret == conn.secret) || (conn.refresh.is_some() && k.refresh == conn.refresh) || same_person
                }
            })
        });
        if conn.import_ref.as_ref().map(|r| existing.refs.contains(r)).unwrap_or(false) {
            item.status = Status::AlreadyImported;
            item.reason = Some("Imported before.".into());
        } else if let Some(k) = known {
            item.status = Status::InKeiko;
            item.reason = Some(format!("Already in Keiko as {}.", k.name));
        } else if !seen.insert((keiko_id.clone(), identity)) {
            item.status = Status::Repeated;
            item.reason = Some("Same account as an earlier entry in this file.".into());
        } else {
            item.status = Status::Ready;
            if !conn.active {
                item.notes.push("Off in 9router, so it arrives turned off.".into());
            }
            if rt.provider_overrides.get(&keiko_id) == Some(&false) {
                item.notes.push("This provider is turned off in Keiko and stays off.".into());
            }
            if let Some(n) = new_node.as_ref().and_then(|id| nodes.get(id)) {
                item.notes.push(format!("Adds the custom provider {} with {} {}.", n.name, n.models.len(), if n.models.len() == 1 { "model" } else { "models" }));
            }
            item.conn = Some(conn);
        }
        items.push(item);
    }
    Ok(Plan { items, nodes })
}

/// A Keiko account as the duplicate check reads it: provider, name, both secrets, headers, import mark.
type AccountRow = (String, String, Option<String>, Option<String>, Value, Option<String>);

async fn existing(s: &AppState) -> Result<Existing, ApiError> {
    let rows: Vec<AccountRow> = sqlx::query_as("SELECT provider_id, name, secret_enc, refresh_token_enc, extra_headers, import_ref FROM provider_connections").fetch_all(&s.db).await?;
    let mut e = Existing::default();
    for (provider, name, secret, refresh, headers, import_ref) in rows {
        if let Some(r) = import_ref {
            e.refs.insert(r);
        }
        let account = headers.get(codex::ACCOUNT_HEADER).and_then(Value::as_str).map(str::to_string);
        let secret = secret.and_then(|x| s.crypto.decrypt(&x));
        let person = if provider == codex::PROVIDER { chatgpt_person(secret.as_deref()).or_else(|| name.contains('@').then(|| name.trim().to_lowercase())) } else { None };
        e.accounts.entry(provider).or_default().push(Known { name, secret, refresh: refresh.and_then(|x| s.crypto.decrypt(&x)), account, person });
    }
    Ok(e)
}

fn parse(body: &[u8]) -> Result<Value, ApiError> {
    if body.len() > MAX_FILE_BYTES + 1024 * 1024 {
        return Err(ApiError::bad("The file is larger than 8 MB."));
    }
    serde_json::from_slice(body).map_err(|_| ApiError::bad("The file isn't valid JSON. Pick the backup that 9router downloaded."))
}

fn counts(items: &[Item]) -> Value {
    let n = |st: Status| items.iter().filter(|i| i.status == st).count();
    json!({"ready": n(Status::Ready), "already_imported": n(Status::AlreadyImported), "in_keiko": n(Status::InKeiko), "repeated": n(Status::Repeated), "unsupported": n(Status::Unsupported)})
}

/// Shows what importing the backup in the request body would do, without saving anything.
pub async fn preview(State(s): State<AppState>, a: Admin, body: Bytes) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let file = parse(&body)?;
    let p = plan(&s, &file, &existing(&s).await?)?;
    let sign_ins = p.items.iter().any(|i| i.status == Status::Ready && i.kind == "sign_in");
    Ok(Json(json!({"items": p.items, "counts": counts(&p.items), "rotating_sign_ins": sign_ins})))
}

/// Imports the chosen accounts. The body is `{"file": <backup>, "keys": [...]}`; the file is
/// read again so the result always matches what Keiko holds at this moment. Accounts are
/// added beside what is there, nothing is replaced, and an account imported before is skipped.
pub async fn import(State(s): State<AppState>, a: Admin, body: Bytes) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let mut req = parse(&body)?;
    let file = req.get_mut("file").map(Value::take).ok_or_else(bad_file)?;
    let keys: HashSet<String> = req.get("keys").and_then(Value::as_array).map(|k| k.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let p = plan(&s, &file, &existing(&s).await?)?;
    drop(file);
    let chosen: Vec<&Item> = p.items.iter().filter(|i| keys.contains(&i.key) && i.status == Status::Ready).collect();
    let mut tx = s.db.begin().await?;
    let mut added_nodes = Vec::new();
    for id in chosen.iter().filter_map(|i| i.conn.as_ref()?.node.as_ref()).collect::<HashSet<_>>() {
        let Some(n) = p.nodes.get(id) else { continue };
        let made = sqlx::query("INSERT INTO provider_nodes (id, name, format, base_url, headers) VALUES ($1,$2,$3,$4,'{}'::jsonb) ON CONFLICT (id) DO NOTHING")
            .bind(&n.id).bind(&n.name).bind(n.format).bind(&n.base_url).execute(&mut *tx).await?;
        if made.rows_affected() > 0 {
            added_nodes.push(n.id.clone());
            for (model, name, kind) in &n.models {
                sqlx::query("INSERT INTO custom_models (provider_id, model_id, display_name, kind) VALUES ($1,$2,$3,$4) ON CONFLICT (provider_id, model_id) DO NOTHING")
                    .bind(&n.id).bind(model).bind(name).bind(kind).execute(&mut *tx).await?;
            }
        }
    }
    let mut results = Vec::new();
    let mut imported = 0;
    let mut providers = HashSet::new();
    for item in &chosen {
        let Some(c) = item.conn.as_ref() else { continue };
        let done = sqlx::query("INSERT INTO provider_connections (id, provider_id, name, auth_type, secret_enc, refresh_token_enc, token_expires_at, oauth_token_url, oauth_client_id, base_url_override, extra_headers, proxy_url, priority, is_active, import_ref) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15) ON CONFLICT (import_ref) WHERE import_ref IS NOT NULL DO NOTHING")
            .bind(Uuid::new_v4())
            .bind(&c.provider_id)
            .bind(&c.name)
            .bind(c.auth_type)
            .bind(c.secret.as_deref().map(|x| s.crypto.encrypt(x)))
            .bind(c.refresh.as_deref().map(|x| s.crypto.encrypt(x)))
            .bind(c.expires)
            .bind(&c.token_url)
            .bind(c.client_id)
            .bind(&c.base_url)
            .bind(&c.headers)
            .bind(&c.proxy)
            .bind(c.priority)
            .bind(c.active)
            .bind(&c.import_ref)
            .execute(&mut *tx)
            .await?;
        let ok = done.rows_affected() > 0;
        if ok {
            imported += 1;
            providers.insert(c.provider_id.clone());
        }
        results.push(json!({"key": item.key, "imported": ok}));
    }
    tx.commit().await?;
    s.reload().await.map_err(ApiError::from)?;
    let mut providers: Vec<String> = providers.into_iter().collect();
    providers.sort();
    super::audit(&s, &a, "connection.import", "9router", json!({"imported": imported, "skipped": keys.len().saturating_sub(imported), "providers": providers, "custom_providers": added_nodes})).await;
    Ok(Json(json!({"imported": imported, "results": results, "custom_providers": added_nodes})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_proxies_are_checked() {
        assert_eq!(web_url("https://api.example.com/v1/").as_deref(), Some("https://api.example.com/v1"));
        assert_eq!(web_url("https://user:pass@api.example.com/v1"), None);
        assert_eq!(web_url("file:///etc/passwd"), None);
        assert_eq!(web_url("javascript:alert(1)"), None);
        assert!(proxy_url("socks5://user:pw@10.0.0.1:1080").is_some());
        assert!(proxy_url("ftp://10.0.0.1").is_none());
    }

    #[test]
    fn expiry_reads_iso_seconds_and_milliseconds() {
        let t = Utc.timestamp_opt(1_800_000_000, 0).single();
        assert_eq!(when(Some(&json!("2027-01-15T08:00:00.000Z"))), DateTime::parse_from_rfc3339("2027-01-15T08:00:00Z").ok().map(|t| t.with_timezone(&Utc)));
        assert_eq!(when(Some(&json!(1_800_000_000))), t);
        assert_eq!(when(Some(&json!(1_800_000_000_000_i64))), t);
        assert_eq!(when(Some(&json!(true))), None);
    }

    #[test]
    fn a_chatgpt_person_is_the_user_not_the_workspace() {
        let token = |claims: Value| format!("x.{}.y", URL_SAFE_NO_PAD.encode(claims.to_string()));
        let a = token(json!({"https://api.openai.com/auth": {"chatgpt_account_id": "team-1", "chatgpt_user_id": "user-A"}}));
        let b = token(json!({"https://api.openai.com/auth": {"chatgpt_account_id": "team-1", "chatgpt_user_id": "user-B"}}));
        assert_eq!(chatgpt_person(Some(&a)).as_deref(), Some("user-a"));
        assert_ne!(chatgpt_person(Some(&a)), chatgpt_person(Some(&b)));
        assert_eq!(chatgpt_person(Some(&token(json!({"email": "Me@Example.test"})))).as_deref(), Some("me@example.test"));
        assert_eq!(chatgpt_person(Some("not-a-jwt")), None);
    }

    #[test]
    fn endpoint_settings_are_found() {
        let psd = json!({"baseUrl": "https://x", "region": "cn"});
        assert_eq!(endpoint_setting(psd.as_object()), Some(("region", "cn")));
        assert_eq!(endpoint_setting(json!({"baseUrl": "https://x", "chatgptAccountId": "a"}).as_object()), None);
        assert_eq!(endpoint_setting(json!({"region": ""}).as_object()), None);
    }

    #[test]
    fn relay_and_strict_proxies_are_refused() {
        let relay = json!({"id": "p1", "type": "vercel", "proxyUrl": "https://relay.example", "isActive": true});
        let strict = json!({"id": "p2", "proxyUrl": "", "strictProxy": true, "isActive": true});
        let pools: HashMap<&str, &Map<String, Value>> = [("p1", relay.as_object().unwrap()), ("p2", strict.as_object().unwrap())].into();
        let psd = |id: &str| json!({"proxyPoolId": id});
        assert!(account_proxy(psd("p1").as_object(), &pools).is_err());
        assert!(account_proxy(psd("p2").as_object(), &pools).is_err());
        assert!(account_proxy(psd("missing").as_object(), &pools).is_err());
        assert_eq!(account_proxy(psd("__none__").as_object(), &pools), Ok(None));
        let legacy = json!({"connectionProxyEnabled": true, "connectionProxyUrl": "http://10.0.0.2:3128"});
        assert_eq!(account_proxy(legacy.as_object(), &pools), Ok(Some("http://10.0.0.2:3128/".into())));
    }
}
