//! Plan limits of ChatGPT and Claude sign-ins, read from the same usage endpoints that
//! 9router reads (`/backend-api/wham/usage` and `/api/oauth/usage`).
//!
//! A reading goes through [`AppStateInner::ensure_fresh`], so it renews an expiring token
//! under the same row lock as live requests and never spends a rotating refresh token twice.
//! It uses the account's proxy, never returns or logs a token, and keeps the last good
//! reading when a later one fails, so a failure never shows as 0% used.

use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};
use dashmap::DashMap;
use serde::Serialize;
use serde_json::Value;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::state::{AppStateInner, Connection};
use crate::{claude, codex};

/// How long a good reading is reused before the usage endpoint is asked again.
pub const FRESH_FOR: Duration = Duration::from_secs(300);
/// Wait after the usage endpoint answers 429. Claude's rate-limits these reads easily.
pub const AFTER_RATE_LIMIT: Duration = Duration::from_secs(180);
/// Wait after any other failure.
pub const AFTER_FAILURE: Duration = Duration::from_secs(60);
const MAX_BODY: usize = 1024 * 1024;

/// One usage window, such as ChatGPT's 5-hour or weekly limit.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Window {
    pub id: String,
    pub label: String,
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
    /// Window length in seconds when the provider states it.
    pub window_seconds: Option<i64>,
}

/// What one read of a sign-in's usage found.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Reading {
    pub plan: Option<String>,
    pub windows: Vec<Window>,
    pub limit_reached: bool,
    /// ChatGPT's reset credits that are available, shown only; nothing here spends them.
    pub reset_credits: Option<i64>,
}

/// The quota of one account as the dashboard shows it.
#[derive(Serialize, Clone, Debug)]
pub struct Quota {
    /// `ok`, `stale` (an older reading, the newest failed), `unavailable` (no reading yet)
    /// or `unsupported` (Keiko does not read limits for this kind of account).
    pub status: &'static str,
    pub reading: Option<Reading>,
    pub read_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
struct Entry {
    good: Option<(Reading, DateTime<Utc>, Instant)>,
    error: Option<String>,
    retry_at: Option<Instant>,
}

static CACHE: LazyLock<DashMap<Uuid, Entry>> = LazyLock::new(DashMap::new);
static LOCKS: LazyLock<DashMap<Uuid, Arc<tokio::sync::Mutex<()>>>> = LazyLock::new(DashMap::new);

/// The kind of usage endpoint an account has, or none.
pub fn kind(conn: &Connection) -> Option<&'static str> {
    if conn.auth_type != "oauth" {
        return None;
    }
    match conn.provider_id.as_str() {
        codex::PROVIDER => Some("chatgpt"),
        claude::PROVIDER => Some("claude"),
        _ => None,
    }
}

fn snapshot(id: Uuid) -> Quota {
    let e = CACHE.get(&id).map(|e| e.clone()).unwrap_or_default();
    match e.good {
        Some((r, at, _)) => Quota { status: if e.error.is_some() { "stale" } else { "ok" }, reading: Some(r), read_at: Some(at), error: e.error },
        None => Quota { status: "unavailable", reading: None, read_at: None, error: e.error },
    }
}

/// The account's quota: the cached reading while it is fresh, otherwise a new read. `force`
/// skips the five-minute reuse but still waits out a recent 429.
pub async fn get(state: &Arc<AppStateInner>, conn: &Connection, force: bool) -> Quota {
    let Some(kind) = kind(conn) else {
        return Quota { status: "unsupported", reading: None, read_at: None, error: None };
    };
    let lock = LOCKS.entry(conn.id).or_default().clone();
    let _held = lock.lock().await;
    let now = Instant::now();
    if let Some(e) = CACHE.get(&conn.id) {
        let fresh = e.good.as_ref().map(|(_, _, at)| now.duration_since(*at) < FRESH_FOR).unwrap_or(false) && e.error.is_none();
        let waiting = e.retry_at.map(|t| now < t).unwrap_or(false);
        if waiting || (fresh && !force) {
            drop(e);
            return snapshot(conn.id);
        }
    }
    let result = read(state, conn, kind).await;
    let mut e = CACHE.entry(conn.id).or_default();
    match result {
        Ok(r) => {
            e.good = Some((r, Utc::now(), Instant::now()));
            e.error = None;
            e.retry_at = None;
        }
        Err((why, rate_limited)) => {
            e.error = Some(why);
            e.retry_at = Some(Instant::now() + if rate_limited { AFTER_RATE_LIMIT } else { AFTER_FAILURE });
        }
    }
    drop(e);
    snapshot(conn.id)
}

/// Drops what is kept for an account, for example after it is removed.
pub fn forget(id: &Uuid) {
    CACHE.remove(id);
    LOCKS.remove(id);
}

/// `{base}/wham/usage` for a Codex responses URL such as `https://chatgpt.com/backend-api/codex/responses`.
pub fn chatgpt_usage_url(base: &str) -> String {
    let base = base.trim_end_matches('/');
    let root = base.strip_suffix("/codex/responses").or_else(|| base.strip_suffix("/responses")).unwrap_or(base);
    format!("{root}/wham/usage")
}

/// The host part of an Anthropic messages URL such as `https://api.anthropic.com/v1/messages`.
pub fn claude_root(base: &str) -> String {
    let base = base.trim_end_matches('/');
    base.strip_suffix("/v1/messages").or_else(|| base.strip_suffix("/messages")).unwrap_or(base).to_string()
}

async fn read(state: &Arc<AppStateInner>, conn: &Connection, kind: &str) -> Result<Reading, (String, bool)> {
    let conn = state.ensure_fresh(conn).await;
    let token = conn.secret.clone().ok_or_else(|| ("The account has no sign-in token. Sign in again.".to_string(), false))?;
    let client = state.client_for(conn.proxy_url.as_deref());
    let request = if kind == "chatgpt" {
        let base = conn.base_url_override.clone().or_else(|| state.rt().catalog.get(codex::PROVIDER).and_then(|p| p.base_url.clone())).unwrap_or_default();
        let mut r = client
            .get(chatgpt_usage_url(&base))
            .bearer_auth(&token)
            .header("accept", "application/json")
            .header("originator", "codex_cli_rs")
            .header("user-agent", format!("codex_cli_rs/{}", codex::CLI_VERSION));
        if let Some(account) = conn.extra_headers.get(codex::ACCOUNT_HEADER) {
            r = r.header(codex::ACCOUNT_HEADER, account);
        }
        r
    } else {
        let root = match conn.base_url_override.as_deref() {
            Some(base) => claude_root(base),
            None => state.cfg.anthropic_auth_url.trim_end_matches('/').to_string(),
        };
        client
            .get(format!("{root}/api/oauth/usage"))
            .bearer_auth(&token)
            .header("accept", "application/json")
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("anthropic-version", "2023-06-01")
            .header("user-agent", format!("claude-cli/{} (external, {})", claude::CLI_VERSION, claude::ENTRYPOINT))
    };
    let mut resp = request.timeout(Duration::from_secs(15)).send().await.map_err(|_| ("Keiko couldn't reach the usage service.".to_string(), false))?;
    let status = resp.status().as_u16();
    if status == 429 {
        return Err(("The usage service is rate limiting reads. Keiko tries again in 3 minutes.".into(), true));
    }
    if status == 401 || status == 403 {
        return Err(("The usage service refused this sign-in. Signing in again usually fixes it.".into(), false));
    }
    if !(200..300).contains(&status) {
        return Err((format!("The usage service answered HTTP {status}."), false));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| ("The usage service's answer was cut off.".to_string(), false))? {
        if body.len() + chunk.len() > MAX_BODY {
            return Err(("The usage service's answer is too large.".into(), false));
        }
        body.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&body).map_err(|_| ("The usage service didn't answer with JSON.".to_string(), false))?;
    let reading = if kind == "chatgpt" { parse_chatgpt(&v, Utc::now()) } else { parse_claude(&v) };
    if reading.windows.is_empty() {
        return Err(("The usage service answered without any limits Keiko knows.".into(), false));
    }
    Ok(reading)
}

fn pct(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite()).map(|n| n.clamp(0.0, 100.0))
}

fn time(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::Number(n) => {
            let n = n.as_i64()?;
            if n > 1_000_000_000_000 { Utc.timestamp_millis_opt(n).single() } else { Utc.timestamp_opt(n, 0).single() }
        }
        Value::String(s) => DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc)),
        _ => None,
    }
}

/// A readable name for a window of `secs` seconds: 5-hour, Weekly, Daily and so on.
pub fn span(secs: i64) -> String {
    match secs {
        604_800 => "Weekly".into(),
        86_400 => "Daily".into(),
        s if s > 0 && s % 86_400 == 0 => format!("{}-day", s / 86_400),
        s if s > 0 && s % 3_600 == 0 => format!("{}-hour", s / 3_600),
        s if s > 0 => format!("{}-minute", (s + 59) / 60),
        _ => "Limit".into(),
    }
}

fn chatgpt_windows(out: &mut Vec<Window>, prefix: &str, name: &str, limit: &Value, now: DateTime<Utc>) -> bool {
    let body = limit.get("rate_limit").filter(|v| v.is_object()).unwrap_or(limit);
    let mut reached = body.get("limit_reached").and_then(Value::as_bool).unwrap_or(false);
    for (slot, keys, fallback) in [("primary", ["primary_window", "primary"], "Session"), ("secondary", ["secondary_window", "secondary"], "Weekly")] {
        let Some(w) = keys.iter().find_map(|k| body.get(*k)).filter(|w| w.is_object()) else { continue };
        let Some(used) = w.get("used_percent").or_else(|| w.get("percent_used")).and_then(pct) else { continue };
        let secs = w.get("limit_window_seconds").or_else(|| w.get("window_seconds")).and_then(Value::as_i64).filter(|s| *s > 0);
        let resets = w.get("reset_at").or_else(|| w.get("resets_at")).and_then(time).or_else(|| w.get("reset_after_seconds").and_then(Value::as_i64).map(|s| now + ChronoDuration::seconds(s)));
        let base = secs.map(span).unwrap_or_else(|| fallback.to_string());
        let label = if name.is_empty() { base } else { format!("{name}, {}", base.to_lowercase()) };
        reached |= used >= 100.0;
        out.push(Window { id: if prefix.is_empty() { slot.to_string() } else { format!("{prefix}_{slot}") }, label, used_percent: used, resets_at: resets, window_seconds: secs });
    }
    reached
}

fn named<'a>(v: &'a Value, keys: &[&str], ids: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| v.get(*k).filter(|x| x.is_object())).or_else(|| {
        let by = v.get("rate_limits_by_limit_id")?;
        ids.iter().find_map(|k| by.get(*k).filter(|x| x.is_object()))
    }).or_else(|| {
        v.get("additional_rate_limits")?.as_array()?.iter().find(|e| {
            let id = ["limit_name", "metered_feature", "id"].iter().find_map(|k| e.get(*k).and_then(Value::as_str)).unwrap_or("").to_lowercase();
            ids.iter().any(|want| id.contains(want))
        })
    })
}

/// Reads ChatGPT's usage answer: the normal limits, then the code review and Spark limits.
pub fn parse_chatgpt(v: &Value, now: DateTime<Utc>) -> Reading {
    let mut windows = Vec::new();
    let normal = ["rate_limit", "rate_limits"].iter().find_map(|k| v.get(*k).filter(|x| x.is_object())).or_else(|| v.get("rate_limits_by_limit_id").and_then(|b| b.get("codex"))).cloned().unwrap_or(Value::Null);
    let reached = chatgpt_windows(&mut windows, "", "", &normal, now);
    if let Some(r) = named(v, &["code_review_rate_limit", "review_rate_limit"], &["code_review", "codex_review", "review"]) {
        chatgpt_windows(&mut windows, "review", "Code review", r, now);
    }
    if let Some(r) = named(v, &["spark_rate_limit", "gpt_5_3_codex_spark_rate_limit"], &["spark"]) {
        chatgpt_windows(&mut windows, "spark", "Spark", r, now);
    }
    Reading {
        plan: v.get("plan_type").or_else(|| v.get("summary").and_then(|s| s.get("plan"))).and_then(Value::as_str).map(str::to_string),
        windows,
        limit_reached: reached,
        reset_credits: v.get("rate_limit_reset_credits").and_then(|c| c.get("available_count")).and_then(Value::as_i64).map(|n| n.max(0)),
    }
}

fn claude_window(id: String, label: String, w: &Value, used_key: &str, secs: Option<i64>) -> Option<Window> {
    let used = w.get(used_key).and_then(pct)?;
    Some(Window { id, label, used_percent: used, resets_at: w.get("resets_at").and_then(time), window_seconds: secs })
}

/// Reads Claude's usage answer: the 5-hour and weekly windows, weekly windows per model, and
/// extra usage when it is on.
pub fn parse_claude(v: &Value) -> Reading {
    let mut windows = Vec::new();
    windows.extend(claude_window("five_hour".into(), "5-hour".into(), &v["five_hour"], "utilization", Some(18_000)));
    windows.extend(claude_window("seven_day".into(), "Weekly".into(), &v["seven_day"], "utilization", Some(604_800)));
    if let Some(obj) = v.as_object() {
        let mut models: Vec<_> = obj.iter().filter(|(k, w)| k.starts_with("seven_day_") && w.is_object()).collect();
        models.sort_by(|a, b| a.0.cmp(b.0));
        for (k, w) in models {
            let model = k.trim_start_matches("seven_day_").replace('_', " ");
            windows.extend(claude_window(k.clone(), format!("Weekly, {model}"), w, "utilization", Some(604_800)));
        }
    }
    for limit in v.get("limits").and_then(Value::as_array).into_iter().flatten() {
        if limit.get("kind").and_then(Value::as_str) != Some("weekly_scoped") {
            continue;
        }
        let Some(model) = limit.pointer("/scope/model/display_name").and_then(Value::as_str).map(str::trim).filter(|m| !m.is_empty()) else { continue };
        let id = format!("seven_day_{}", model.to_lowercase().replace(' ', "_"));
        if windows.iter().any(|w| w.id == id) {
            continue;
        }
        windows.extend(claude_window(id, format!("Weekly, {}", model.to_lowercase()), limit, "percent", Some(604_800)));
    }
    if v.pointer("/extra_usage/is_enabled").and_then(Value::as_bool) == Some(true) {
        windows.extend(claude_window("extra_usage".into(), "Extra usage this month".into(), &v["extra_usage"], "utilization", None));
    }
    let reached = windows.iter().any(|w| w.used_percent >= 100.0 && w.id != "extra_usage");
    Reading { plan: None, windows, limit_reached: reached, reset_credits: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chatgpt_windows_are_named_by_their_length() {
        let now = Utc.timestamp_opt(1_800_000_000, 0).single().unwrap();
        let v = json!({
            "plan_type": "plus",
            "rate_limit": {"limit_reached": false, "primary_window": {"used_percent": 42.5, "limit_window_seconds": 18000, "reset_after_seconds": 600}, "secondary_window": {"used_percent": 7, "limit_window_seconds": 604800, "reset_at": 1_800_400_000}},
            "code_review_rate_limit": {"primary_window": {"used_percent": 100, "limit_window_seconds": 604800}},
            "rate_limit_reset_credits": {"available_count": 2}
        });
        let r = parse_chatgpt(&v, now);
        assert_eq!(r.plan.as_deref(), Some("plus"));
        let labels: Vec<_> = r.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly", "Code review, weekly"]);
        assert_eq!(r.windows[0].resets_at, Some(now + ChronoDuration::seconds(600)));
        assert_eq!(r.windows[1].resets_at, Utc.timestamp_opt(1_800_400_000, 0).single());
        assert_eq!(r.reset_credits, Some(2));
        assert!(!r.limit_reached, "the code review limit is separate from the normal limit");
    }

    #[test]
    fn chatgpt_without_window_lengths_falls_back_to_position() {
        let r = parse_chatgpt(&json!({"rate_limits": {"primary": {"used_percent": 150}, "secondary": {"percent_used": "x"}}}), Utc::now());
        assert_eq!(r.windows.len(), 1);
        assert_eq!(r.windows[0].label, "Session");
        assert_eq!(r.windows[0].used_percent, 100.0);
        assert!(r.limit_reached);
    }

    #[test]
    fn claude_reads_every_window_kind() {
        let v = json!({
            "five_hour": {"utilization": 12.0, "resets_at": "2027-01-01T05:00:00Z"},
            "seven_day": {"utilization": 30.0, "resets_at": "2027-01-05T00:00:00Z"},
            "seven_day_opus": {"utilization": 55.0, "resets_at": null},
            "seven_day_sonnet": null,
            "limits": [{"kind": "weekly_scoped", "percent": 70, "scope": {"model": {"display_name": "Fable"}}}, {"kind": "other", "percent": 1}],
            "extra_usage": {"is_enabled": true, "utilization": 5.0}
        });
        let r = parse_claude(&v);
        let labels: Vec<_> = r.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly", "Weekly, opus", "Weekly, fable", "Extra usage this month"]);
        assert!(!r.limit_reached);
        assert!(parse_claude(&json!({"five_hour": {"utilization": "n/a"}})).windows.is_empty());
    }

    #[test]
    fn usage_url_follows_the_codex_base() {
        assert_eq!(chatgpt_usage_url("https://chatgpt.com/backend-api/codex/responses"), "https://chatgpt.com/backend-api/wham/usage");
        assert_eq!(chatgpt_usage_url("http://127.0.0.1:9/codex/responses/"), "http://127.0.0.1:9/wham/usage");
        assert_eq!(claude_root("https://api.anthropic.com/v1/messages"), "https://api.anthropic.com");
        assert_eq!(span(18_000), "5-hour");
        assert_eq!(span(604_800), "Weekly");
        assert_eq!(span(172_800), "2-day");
    }
}
