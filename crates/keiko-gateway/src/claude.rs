//! Login Claude Code (OAuth authorization code + PKCE) dan penyesuaian request untuk
//! provider `claude`. Padanan `providers/registry/claude.js` dan `utils/claudeCloaking.js`
//! di 9router.
//!
//! Sama seperti Codex: browser pengguna diarahkan ke `http://localhost:<port>/callback` di
//! komputernya sendiri, jadi pengguna menempel alamat callback ke dashboard. State alur
//! dititipkan ke klien dalam bentuk terenkripsi.
//!
//! Peringatan: Anthropic hanya mengizinkan OAuth ini untuk Claude Code dan aplikasi
//! resminya. Token langganan yang dipakai lewat gateway bisa membuat akun dibatasi atau
//! dibanned.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use uuid::Uuid;

use crate::auth::ApiError;
use crate::crypto::random_token;
use crate::state::{AppState, Connection};

pub const PROVIDER: &str = "claude";
pub const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const SCOPE: &str = "org:create_api_key user:profile user:inference";
pub(crate) const CLI_VERSION: &str = "2.1.337";
pub(crate) const ENTRYPOINT: &str = "cli";
const FLOW_MINUTES: i64 = 30;

const SYSTEM_PROMPT: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
const BILLING_PREFIX: &str = "x-anthropic-billing-header:";

/// Redirect yang dipakai 9router: port dashboard yang sedang dibuka pengguna.
pub fn redirect_uri(port: &str) -> String {
    format!("http://localhost:{port}/callback")
}

/// Halaman login milik Claude Code (`claude.ai`), bukan API host. `anthropic_auth_url`
/// hanya dipakai untuk endpoint token dan kuota.
pub const AUTHORIZE_URL: &str = "https://claude.ai/oauth/authorize";

#[derive(Serialize, Deserialize)]
struct Flow {
    verifier: String,
    state: String,
    redirect_uri: String,
    user: Uuid,
    expires: i64,
}

/// Mulai login: (alamat halaman login, alur terenkripsi untuk dikirim balik saat selesai).
pub fn start(state: &AppState, user: Uuid, port: &str) -> (String, String) {
    let redirect = redirect_uri(port);
    let flow = Flow { verifier: random_token(48), state: random_token(24), redirect_uri: redirect.clone(), user, expires: chrono::Utc::now().timestamp() + FLOW_MINUTES * 60 };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("code", "true")
        .append_pair("client_id", CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect)
        .append_pair("scope", SCOPE)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &flow.state)
        .finish();
    let sealed = state.crypto.encrypt(&json!(flow).to_string());
    (format!("{AUTHORIZE_URL}?{query}"), sealed)
}

/// Ambil code dari tempelan: alamat callback lengkap, query-nya saja, `code#state`, atau code polos.
fn read_callback(pasted: &str, expected_state: &str) -> Result<(String, String), ApiError> {
    let text = pasted.trim();
    let missing = || ApiError::bad("alamat itu tidak memuat kode login").with_code("oauth_no_code");
    if text.is_empty() {
        return Err(missing());
    }
    if !text.contains('=') && !text.contains('/') && !text.contains('#') {
        return Ok((text.to_string(), expected_state.to_string()));
    }
    if !text.contains('=') && !text.contains('/') {
        let (code, st) = text.split_once('#').unwrap_or((text, ""));
        return Ok((code.to_string(), if st.is_empty() { expected_state.to_string() } else { st.to_string() }));
    }
    let query = text.split_once('?').map(|(_, q)| q).unwrap_or(text);
    let (query, fragment) = query.split_once('#').map(|(q, f)| (q, f.to_string())).unwrap_or((query, String::new()));
    let get = |name: &str| url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty());
    if get("error").is_some() {
        return Err(ApiError::bad("login dibatalkan atau ditolak Anthropic").with_code("oauth_denied"));
    }
    let code = get("code").ok_or_else(missing)?;
    if get("state").is_some_and(|s| s != expected_state) {
        return Err(ApiError::bad("alamat itu berasal dari percobaan login lain").with_code("oauth_state_mismatch"));
    }
    let st = get("state").unwrap_or_else(|| if fragment.is_empty() { expected_state.to_string() } else { fragment });
    Ok((code, st))
}

pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub email: Option<String>,
}

fn jwt_payload(token: &str) -> Value {
    token.split('.').nth(1).and_then(|p| URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// Selesaikan login: periksa alur, lalu tukar code dengan token. Anthropic menerima JSON di sini.
pub async fn finish(state: &AppState, user: Uuid, sealed: &str, pasted: &str) -> Result<Tokens, ApiError> {
    let expired = || ApiError::bad("percobaan login sudah kedaluwarsa; mulai lagi").with_code("oauth_flow_expired");
    let flow: Flow = state.crypto.decrypt(sealed).and_then(|f| serde_json::from_str(&f).ok()).ok_or_else(expired)?;
    if flow.user != user || flow.expires < chrono::Utc::now().timestamp() {
        return Err(expired());
    }
    let (code, st) = read_callback(pasted, &flow.state)?;
    let payload = json!({
        "code": code,
        "state": st,
        "grant_type": "authorization_code",
        "client_id": CLIENT_ID,
        "redirect_uri": flow.redirect_uri,
        "code_verifier": flow.verifier,
    });
    let resp = state.http.post(token_url(state)).timeout(Duration::from_secs(30)).json(&payload).send().await.map_err(|e| {
        tracing::warn!(error = %e, "endpoint token Anthropic tidak terjangkau");
        ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "gateway tidak bisa menghubungi Anthropic").with_code("oauth_unreachable")
    })?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let access = body.get("access_token").and_then(|v| v.as_str()).filter(|_| status.is_success());
    let Some(access) = access else {
        let reason = body.pointer("/error/message").or_else(|| body.get("error_description")).or_else(|| body.get("error")).and_then(|v| v.as_str()).unwrap_or("tanpa keterangan");
        tracing::warn!(%status, reason, "Anthropic menolak kode login");
        return Err(ApiError::bad("Anthropic menolak kode login itu").with_code("oauth_exchange_failed"));
    };
    let id = jwt_payload(body.get("id_token").and_then(|v| v.as_str()).unwrap_or(""));
    let email = body.get("account").and_then(|a| a.get("email_address")).or_else(|| body.get("email")).and_then(|v| v.as_str()).map(str::to_string).or_else(|| id.get("email").and_then(|v| v.as_str()).map(str::to_string));
    Ok(Tokens {
        access: access.to_string(),
        refresh: body.get("refresh_token").and_then(|v| v.as_str()).map(str::to_string),
        expires_at: chrono::Utc::now() + chrono::Duration::seconds(body.get("expires_in").and_then(|v| v.as_i64()).unwrap_or(3600)),
        email,
    })
}

pub fn token_url(state: &AppState) -> String {
    format!("{}/v1/oauth/token", state.cfg.anthropic_auth_url.trim_end_matches('/'))
}

/// Body refresh token Claude: JSON, hanya `client_id` (tanpa client secret).
pub fn refresh_body(refresh_token: &str) -> Value {
    json!({"grant_type": "refresh_token", "refresh_token": refresh_token, "client_id": CLIENT_ID})
}

fn is_oauth(conn: &Connection) -> bool {
    conn.auth_type == "oauth" && conn.secret.as_deref().is_some_and(|s| s.contains("sk-ant-oat"))
}

fn is_official(base: &str) -> bool {
    let raw = base.trim();
    if raw.is_empty() {
        return true;
    }
    match url::Url::parse(raw) {
        Ok(u) => u.scheme() == "https" && u.host_str() == Some("api.anthropic.com") && matches!(u.port(), None | Some(443)),
        Err(_) => false,
    }
}

fn first_user_text(body: &Value) -> String {
    let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) else { return String::new() };
    for m in msgs {
        if m.get("role").and_then(|r| r.as_str()) != Some("user") {
            continue;
        }
        match m.get("content") {
            Some(Value::String(s)) => return s.clone(),
            Some(Value::Array(blocks)) => {
                let mut fallback = String::new();
                for b in blocks {
                    if b.get("type").and_then(|t| t.as_str()) != Some("text") {
                        continue;
                    }
                    if let Some(t) = b.get("text").and_then(|t| t.as_str()) {
                        if fallback.is_empty() {
                            fallback = t.to_string();
                        }
                        if !t.trim_start().to_lowercase().starts_with("<system-reminder>") {
                            return t.to_string();
                        }
                    }
                }
                if !fallback.is_empty() {
                    return fallback;
                }
            }
            _ => {}
        }
    }
    String::new()
}

fn build_hash(msg: &str) -> String {
    let units: Vec<u16> = msg.encode_utf16().collect();
    let sampled: String = [4usize, 7, 20].iter().map(|&i| char::from_u32(units.get(i).map(|u| *u as u32).unwrap_or(0x30)).unwrap_or('0')).collect();
    let digest = Sha256::digest(format!("59cf53e54c78{sampled}{CLI_VERSION}").as_bytes());
    hex::encode(digest)[..3].to_string()
}

const PRIME64_1: u64 = 0x9E37_79B1_85EB_CA87;
const PRIME64_2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const PRIME64_3: u64 = 0x1656_67B1_9E37_79F9;
const PRIME64_4: u64 = 0x85EB_CA77_C2B2_AE63;
const PRIME64_5: u64 = 0x27D4_EB2F_1656_67C5;
const CCH_SEED: u64 = 0x4D65_9218_E32A_3268;

fn rotl(v: u64, n: u32) -> u64 {
    v.rotate_left(n)
}

fn round(acc: u64, input: u64) -> u64 {
    rotl(acc.wrapping_add(input.wrapping_mul(PRIME64_2)), 31).wrapping_mul(PRIME64_1)
}

fn merge_round(acc: u64, v: u64) -> u64 {
    (acc ^ round(0, v)).wrapping_mul(PRIME64_1).wrapping_add(PRIME64_4)
}

/// xxHash64, sama dengan `xxHash64` di `claudeCloaking.js` (seed 64-bit).
pub fn xxhash64(data: &[u8], seed: u64) -> u64 {
    let len = data.len();
    let mut offset = 0usize;
    let mut hash;
    if len >= 32 {
        let mut v1 = seed.wrapping_add(PRIME64_1).wrapping_add(PRIME64_2);
        let mut v2 = seed.wrapping_add(PRIME64_2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(PRIME64_1);
        let limit = len - 32;
        while offset <= limit {
            let rd = |o: usize| u64::from_le_bytes(data[o..o + 8].try_into().unwrap());
            v1 = round(v1, rd(offset));
            v2 = round(v2, rd(offset + 8));
            v3 = round(v3, rd(offset + 16));
            v4 = round(v4, rd(offset + 24));
            offset += 32;
        }
        hash = rotl(v1, 1).wrapping_add(rotl(v2, 7)).wrapping_add(rotl(v3, 12)).wrapping_add(rotl(v4, 18));
        hash = merge_round(hash, v1);
        hash = merge_round(hash, v2);
        hash = merge_round(hash, v3);
        hash = merge_round(hash, v4);
    } else {
        hash = seed.wrapping_add(PRIME64_5);
    }
    hash = hash.wrapping_add(len as u64);
    while offset + 8 <= len {
        hash ^= round(0, u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap()));
        hash = rotl(hash, 27).wrapping_mul(PRIME64_1).wrapping_add(PRIME64_4);
        offset += 8;
    }
    if offset + 4 <= len {
        hash ^= (u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as u64).wrapping_mul(PRIME64_1);
        hash = rotl(hash, 23).wrapping_mul(PRIME64_2).wrapping_add(PRIME64_3);
        offset += 4;
    }
    while offset < len {
        hash ^= (data[offset] as u64).wrapping_mul(PRIME64_5);
        hash = rotl(hash, 11).wrapping_mul(PRIME64_1);
        offset += 1;
    }
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(PRIME64_2);
    hash ^= hash >> 29;
    hash = hash.wrapping_mul(PRIME64_3);
    hash ^= hash >> 32;
    hash
}

/// CCH dihitung atas body final: model dan `max_tokens` dihapus.
pub fn compute_cch(body_string: &str) -> String {
    let view = strip_model_and_max(body_string);
    format!("{:05x}", xxhash64(view.as_bytes(), CCH_SEED) & 0xF_FFFF)
}

/// Hapus `"model":"…"` (diganti string kosong) dan anggota `"max_tokens":N` dari JSON,
/// sama seperti dua regex di `computeCch` 9router: `"model":"[^"]*"` → `"model":""`,
/// `"max_tokens":\d+,|,?"max_tokens":\d+` → kosong.
fn strip_model_and_max(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"\"model\":\"") {
            out.extend_from_slice(b"\"model\":\"\"");
            i += b"\"model\":\"".len();
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"\"max_tokens\":") {
            let mut j = i + b"\"max_tokens\":".len();
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b',' {
                j += 1;
                i = j;
                continue;
            }
            // Tanpa koma sesudahnya: buang juga koma pemisah sebelumnya.
            if out.last() == Some(&b',') {
                out.pop();
            }
            i = j;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn has_identity(system: &Value) -> bool {
    let texts: Vec<&str> = match system {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(|b| b.get("text").and_then(|t| t.as_str())).filter(|t| !t.starts_with(BILLING_PREFIX)).collect(),
        _ => vec![],
    };
    texts.iter().any(|t| t.contains("You are Claude Code") || t.contains("Claude Agent SDK"))
}

fn canonical_model(model: &str) -> String {
    let m = model.to_lowercase();
    let m = m.split('[').next().unwrap_or(&m).to_string();
    m.rsplit('/').next().unwrap_or(&m).to_string()
}

fn is_heavy(model: &str) -> bool {
    let c = canonical_model(model);
    c.starts_with("claude-opus") || c.starts_with("claude-sonnet")
}

fn is_sonnet5(model: &str) -> bool {
    let c = canonical_model(model);
    c == "claude-sonnet-5" || c.starts_with("claude-sonnet-5-")
}

/// Klien Claude Code asli (UA + X-App + beta/billing + entrypoint native). Salinan
/// `detectClaudeCodeRequest` 9router; dipakai hanya untuk memilih bentuk header, bukan auth.
fn confirmed_native(ua: &str, x_app: &str, client_beta: &str, body: &Value) -> bool {
    let entrypoint = ua
        .split("claude-cli/")
        .nth(1)
        .and_then(|rest| rest.split(' ').nth(1))
        .and_then(|p| p.strip_prefix("(external,"))
        .map(|p| p.trim_end_matches(')').trim())
        .unwrap_or("");
    let native = matches!(entrypoint, "cli" | "sdk-cli" | "sdk-ts" | "claude-vscode");
    let flags: Vec<&str> = client_beta.split(',').map(str::trim).filter(|f| !f.is_empty()).collect();
    let has_cc_beta = flags.contains(&"claude-code-20250219");
    let billing = body.get("system").and_then(|s| s.as_array()).is_some_and(|a| a.iter().any(|b| b.get("text").and_then(|t| t.as_str()).is_some_and(|t| t.starts_with(BILLING_PREFIX))));
    let strong = x_app.trim().eq_ignore_ascii_case("cli") && !entrypoint.is_empty() && (has_cc_beta || billing);
    strong && native && billing
}

fn body_has_mid_system(body: &Value) -> bool {
    let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) else { return false };
    let mut saw_user = false;
    for m in msgs {
        match m.get("role").and_then(|r| r.as_str()) {
            Some("user") => saw_user = true,
            Some("system") if saw_user => return true,
            _ => {}
        }
    }
    false
}

fn body_has_tool_type(body: &Value, pred: impl Fn(&str, &str) -> bool) -> bool {
    body.get("tools").and_then(|t| t.as_array()).is_some_and(|tools| {
        tools.iter().any(|t| {
            let ty = t.get("type").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            let name = t.get("name").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            pred(&ty, &name)
        })
    })
}

fn body_has_1h_cache(body: &Value) -> bool {
    let has_ttl = |v: &Value| v.get("cache_control").and_then(|c| c.get("ttl")).and_then(|t| t.as_str()) == Some("1h");
    let sys = body.get("system").and_then(|s| s.as_array()).is_some_and(|a| a.iter().any(has_ttl));
    let tools = body.get("tools").and_then(|t| t.as_array()).is_some_and(|a| a.iter().any(has_ttl));
    let msgs = body.get("messages").and_then(|m| m.as_array()).is_some_and(|a| {
        a.iter().any(|m| m.get("content").and_then(|c| c.as_array()).is_some_and(|blocks| blocks.iter().any(has_ttl)))
    });
    sys || tools || msgs
}

/// Susun header `anthropic-beta` per model dan per isi body, seperti `selectClaudeBeta`
/// 9router. Klien Claude Code asli mempertahankan beta-nya sendiri; klien lain mendapat
/// profil gateway.
fn select_beta(model: &str, body: &Value, oauth: bool, client_beta: &str) -> String {
    let native = confirmed_native(
        body.get("__ua").and_then(|v| v.as_str()).unwrap_or(""),
        body.get("__x_app").and_then(|v| v.as_str()).unwrap_or(""),
        client_beta,
        body,
    );
    let requested: Vec<String> = client_beta.split(',').map(str::trim).filter(|f| !f.is_empty()).map(str::to_string).collect();
    let mut flags: Vec<String> = if native && !requested.is_empty() { requested.clone() } else { vec![] };
    let mut add = |f: &str| {
        if !flags.iter().any(|x| x == f) {
            flags.push(f.to_string());
        }
    };
    let heavy = is_heavy(model);
    let sonnet5 = is_sonnet5(model);
    let mid = body_has_mid_system(body) || requested.iter().any(|f| f == "mid-conversation-system-2026-04-07");
    let thinking_off = body.pointer("/thinking/type").and_then(|t| t.as_str()) == Some("disabled");
    add("claude-code-20250219");
    if oauth { add("oauth-2025-04-20"); }
    if requested.iter().any(|f| f == "context-1m-2025-08-07") || model.to_lowercase().contains("[1m]") {
        add("context-1m-2025-08-07");
    }
    add("interleaved-thinking-2025-05-14");
    add("thinking-token-count-2026-05-13");
    add("context-management-2025-06-27");
    if mid {
        add("mid-conversation-system-2026-04-07");
        if !sonnet5 { add("mid-conversation-tool-changes-2026-07-01"); }
    } else if !sonnet5 && heavy {
        add("mid-conversation-tool-changes-2026-07-01");
    }
    if body.get("messages").and_then(|m| m.as_array()).is_some_and(|a| a.iter().any(|m| m.get("output_config").is_some())) {
        add("mid-conversation-output-config-2026-07-01");
    }
    if canonical_model(model) == "claude-opus-5-5" || canonical_model(model).contains("fable-5-1") {
        add("per-turn-control-2026-07-01");
    }
    if heavy { add("inline-tools-2026-09-15"); }
    if heavy || body_has_tool_type(body, |ty, name| ty.starts_with("advisor_") || name.starts_with("advisor_")) {
        add("advisor-tool-2026-03-01");
    }
    if heavy || body_has_tool_type(body, |ty, name| ty.contains("tool_search") || name.contains("tool_search")) {
        add("advanced-tool-use-2025-11-20");
    }
    if heavy { add("effort-2025-11-24"); }
    if oauth || body_has_1h_cache(body) { add("extended-cache-ttl-2025-04-11"); }
    if body.get("speed").and_then(|s| s.as_str()) == Some("fast") { add("fast-mode-2026-02-01"); }
    if !thinking_off && body.pointer("/thinking/display").and_then(|d| d.as_str()) == Some("updates") {
        add("thinking-display-updates-2026-08-18");
    }
    for r in &requested { add(r); }
    flags.join(",")
}

/// Perbaiki kombinasi parameter yang ditolak Anthropic dengan HTTP 400, sama seperti
/// `sanitizeClaudeRequestParams` 9router: tool_choice paksa saat thinking, `top_k`, `top_p`.
fn sanitize(body: &mut Value) {
    let thinking = matches!(body.pointer("/thinking/type").and_then(|t| t.as_str()), Some("enabled") | Some("adaptive"));
    let forced = match body.get("tool_choice") {
        Some(Value::String(s)) => s == "any",
        Some(Value::Object(o)) => matches!(o.get("type").and_then(|t| t.as_str()), Some("any") | Some("tool")),
        _ => false,
    };
    if forced && thinking {
        let parallel = body.get("tool_choice").and_then(|t| t.get("disable_parallel_tool_use")).cloned();
        if let Some(o) = body.as_object_mut() {
            let mut auto = json!({"type": "auto"});
            if let Some(p) = parallel { auto["disable_parallel_tool_use"] = p; }
            o.insert("tool_choice".into(), auto);
        }
    }
    if let Some(o) = body.as_object_mut() {
        o.remove("top_k");
        let low = o.get("top_p").is_some_and(|p| p.as_f64().map(|n| n < 0.95).unwrap_or(true));
        if o.get("top_p").is_some() && ((thinking && low) || o.contains_key("temperature")) {
            o.remove("top_p");
        }
    }
}

/// Hapus `temperature` untuk semua model Claude, sama seperti `stripUnsupportedParams`
/// 9router (Anthropic menolaknya dengan 400 saat thinking aktif).
fn strip_unsupported(body: &mut Value) {
    if let Some(o) = body.as_object_mut() {
        o.remove("temperature");
    }
}

/// Siapkan body untuk Anthropic dengan token OAuth Claude Code: saring parameter,
/// identitas Claude Code, baris billing bertanda `cch`, dan `metadata.user_id` JSON.
/// Urutannya sama dengan `finalizeClaudeRequest` 9router.
pub fn prepare(conn: &Connection, mut body: Value) -> (Value, String) {
    strip_unsupported(&mut body);
    sanitize(&mut body);
    if !is_oauth(conn) {
        return (body, String::new());
    }
    let mut system: Vec<Value> = match body.get("system").take() {
        Some(Value::String(s)) if !s.trim().is_empty() => vec![json!({"type": "text", "text": s})],
        Some(Value::Array(a)) => a.clone(),
        Some(_) => vec![],
        _ => vec![],
    };
    system.retain(|b| !b.get("text").and_then(|t| t.as_str()).is_some_and(|t| t.starts_with(BILLING_PREFIX)));
    if !has_identity(&Value::Array(system.clone())) {
        system.insert(0, json!({"type": "text", "text": SYSTEM_PROMPT}));
    }
    let msg = first_user_text(&body);
    let billing = format!("{BILLING_PREFIX} cc_version={CLI_VERSION}.{}; cc_entrypoint={ENTRYPOINT}; cch=00000;", build_hash(&msg));
    system.insert(0, json!({"type": "text", "text": billing}));
    body["system"] = json!(system);
    let seed = conn.id.to_string();
    let device: String = hex::encode(Sha256::digest(format!("claude-device:{seed}")));
    let account: String = hex::encode(Sha256::digest(format!("claude-account:{seed}")));
    let uuid = |h: &str| format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]);
    let session = uuid(&hex::encode(Sha256::digest(format!("claude-session:{seed}"))));
    let user_id = json!({"device_id": device, "account_uuid": uuid(&account), "session_id": session}).to_string();
    if let Some(o) = body.as_object_mut() {
        let md = o.entry("metadata").or_insert_with(|| json!({}));
        if md.is_object() {
            md["user_id"] = json!(user_id);
        } else {
            *md = json!({"user_id": user_id});
        }
    }
    // Tanda tangani: body dengan placeholder `cch=00000;` dihitung, lalu cch ditulis.
    let signed = sign(&body);
    (signed, user_id)
}

fn find_billing(body: &Value) -> Option<String> {
    let system = body.get("system")?.as_array()?;
    system.iter().find_map(|b| b.get("text").and_then(|t| t.as_str()).filter(|t| t.starts_with(BILLING_PREFIX)).map(str::to_string))
}

fn set_billing(body: &mut Value, text: &str) {
    if let Some(system) = body.get_mut("system").and_then(|s| s.as_array_mut()) {
        for b in system.iter_mut() {
            if b.get("text").and_then(|t| t.as_str()).is_some_and(|t| t.starts_with(BILLING_PREFIX)) {
                b["text"] = json!(text);
                return;
            }
        }
    }
}

fn sign(body: &Value) -> Value {
    let Some(current) = find_billing(body) else { return body.clone() };
    let mut result = body.clone();
    set_billing(&mut result, &current);
    let cch = compute_cch(&serde_json::to_string(&result).unwrap_or_default());
    set_billing(&mut result, &current.replace("cch=00000;", &format!("cch={cch};")));
    result
}

/// Header yang dipakai Claude Code untuk OAuth. `Accept` sengaja `application/json`.
/// Argumen `client_ua`/`client_beta` meneruskan identitas klien yang memang Claude Code
/// (hanya untuk memilih beta dan menyalin request id-nya), bukan dipakai untuk auth.
pub fn headers(conn: &Connection, base: &str, client_ua: &str, client_beta: &str, body: &Value) -> Vec<(&'static str, String)> {
    if !is_oauth(conn) {
        return vec![];
    }
    let model = body.get("model").and_then(|m| m.as_str()).unwrap_or("");
    let mut probe = body.clone();
    if let Some(o) = probe.as_object_mut() {
        o.insert("__ua".into(), json!(client_ua));
        o.insert("__x_app".into(), json!("cli"));
    }
    let beta = select_beta(model, &probe, true, client_beta);
    let mut h: Vec<(&'static str, String)> = vec![
        ("anthropic-beta", beta),
        ("anthropic-dangerous-direct-browser-access", "true".to_string()),
        ("user-agent", format!("claude-cli/{CLI_VERSION} (external, {ENTRYPOINT})")),
        ("x-app", "cli".to_string()),
        ("x-stainless-retry-count", "0".to_string()),
        ("x-stainless-runtime-version", "v26.12.1".to_string()),
        ("x-stainless-package-version", "0.128.0".to_string()),
        ("x-stainless-runtime", "node".to_string()),
        ("x-stainless-lang", "js".to_string()),
        ("x-stainless-timeout", "600".to_string()),
    ];
    if let Some(sid) = body.pointer("/metadata/user_id").and_then(|v| v.as_str()).and_then(|s| serde_json::from_str::<Value>(s).ok()).and_then(|v| v.get("session_id").and_then(|s| s.as_str()).map(str::to_string)) {
        h.push(("x-claude-code-session-id", sid));
    }
    if is_official(base) {
        h.push(("accept", "application/json".to_string()));
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn conn() -> Connection {
        Connection {
            id: Uuid::nil(),
            provider_id: PROVIDER.into(),
            name: "c".into(),
            auth_type: "oauth".into(),
            secret: Some("sk-ant-oat01-abc".into()),
            refresh_token: None,
            token_expires_at: None,
            oauth_token_url: None,
            oauth_client_id: None,
            base_url_override: None,
            extra_headers: HashMap::new(),
            proxy_url: None,
            priority: 1,
            metadata: serde_json::json!({}),
            llm_token: None,
        }
    }

    #[test]
    fn callback_accepts_url_query_and_fragments() {
        let code = |s: &str| read_callback(s, "st").map_err(|e| e.code.unwrap());
        assert_eq!(code("http://localhost:3100/callback?code=sk-1&state=st").unwrap(), ("sk-1".into(), "st".into()));
        assert_eq!(code("code=sk-2#st").unwrap(), ("sk-2".into(), "st".into()));
        assert_eq!(code("sk-ant-oat01-plain").unwrap(), ("sk-ant-oat01-plain".into(), "st".into()));
        assert_eq!(code("http://localhost:3100/callback?code=sk-1&state=other").unwrap_err(), "oauth_state_mismatch");
        assert_eq!(code("http://localhost:3100/callback?error=access_denied&state=st").unwrap_err(), "oauth_denied");
        assert_eq!(code("http://localhost:3100/callback").unwrap_err(), "oauth_no_code");
        assert_eq!(code("").unwrap_err(), "oauth_no_code");
    }

    #[test]
    fn cch_matches_9router_reference() {
        // Nilai acuan dari open-sse/utils/claudeCloaking.js (computeCch, computeBuildHash) di 9router.
        assert_eq!(xxhash64(b"", 0), 0xEF46_DB37_51D8_E999);
        assert_eq!(xxhash64(b"abc", CCH_SEED), 0xDFC4_F4D6_9136_99B6);
        assert_eq!(xxhash64(b"The quick brown fox jumps over the lazy dog 1234567890", CCH_SEED), 0x37A6_98AB_92D8_CA31);
        assert_eq!(compute_cch(r#"{"model":"claude-sonnet-5","max_tokens":100,"system":[{"type":"text","text":"x"}]}"#), "0f3a6");
        assert_eq!(compute_cch(r#"{"model":"m","messages":[{"role":"user","content":"halo"}]}"#), "1e433");
        assert_eq!(build_hash("halo"), "089");
    }

    #[test]
    fn body_gets_identity_billing_and_signature() {
        let (b, _) = prepare(&conn(), json!({"model": "claude-sonnet-5", "max_tokens": 10, "system": "singkat", "messages": [{"role": "user", "content": "halo"}]}));
        let sys = b["system"].as_array().unwrap();
        assert_eq!(sys[0]["text"].as_str().unwrap().split(' ').next(), Some("x-anthropic-billing-header:"));
        assert_eq!(sys[1]["text"], SYSTEM_PROMPT);
        assert_eq!(sys[2]["text"], "singkat");
        let billing = sys[0]["text"].as_str().unwrap();
        assert!(billing.contains(&format!("cc_version={CLI_VERSION}.")));
        assert!(billing.contains("cc_entrypoint=cli;"));
        assert!(!billing.contains("cch=00000;"));
        let md: Value = serde_json::from_str(b["metadata"]["user_id"].as_str().unwrap()).unwrap();
        assert!(md["device_id"].is_string() && md["account_uuid"].is_string() && md["session_id"].is_string());
    }

    #[test]
    fn official_base_matches_9router() {
        assert!(is_official("https://api.anthropic.com"));
        assert!(is_official("https://api.anthropic.com/v1/messages"));
        assert!(is_official("https://api.anthropic.com:443/v1/messages"));
        assert!(!is_official("http://api.anthropic.com/v1/messages"));
        assert!(!is_official("https://api.anthropic.com.evil.example/v1/messages"));
        assert!(!is_official("https://api.anthropic.com:8443/v1/messages"));
    }

    #[test]
    fn headers_only_for_oauth_tokens() {
        let body = json!({"model": "claude-sonnet-5", "messages": []});
        assert!(!headers(&conn(), "https://api.anthropic.com/v1/messages", "", "", &body).is_empty());
        let mut c = conn();
        c.secret = Some("sk-ant-api03-key".into());
        assert!(headers(&c, "https://api.anthropic.com/v1/messages", "", "", &body).is_empty());
    }

    #[test]
    fn beta_flags_follow_model_like_9router() {
        let body = json!({"messages": [{"role": "user", "content": "halo"}]});
        let haiku = headers(&conn(), "https://api.anthropic.com/v1/messages", "", "", &json!({"model": "claude-haiku-4-5-20251001", "messages": body["messages"]}))[0].1.clone();
        assert!(haiku.contains("claude-code-20250219"));
        assert!(haiku.contains("extended-cache-ttl-2025-04-11"));
        assert!(!haiku.contains("advanced-tool-use-2025-11-20"), "haiku bukan heavy: {haiku}");
        assert!(!haiku.contains("advisor-tool-2026-03-01"));
        let sonnet = headers(&conn(), "https://api.anthropic.com/v1/messages", "", "", &json!({"model": "claude-sonnet-5", "messages": body["messages"]}))[0].1.clone();
        for f in ["claude-code-20250219", "oauth-2025-04-20", "inline-tools-2026-09-15", "advisor-tool-2026-03-01", "effort-2025-11-24", "extended-cache-ttl-2025-04-11"] {
            assert!(sonnet.contains(f), "kurang {f}: {sonnet}");
        }
        assert!(!sonnet.contains("mid-conversation-tool-changes-2026-07-01"));
        let opus = headers(&conn(), "https://api.anthropic.com/v1/messages", "", "", &json!({"model": "claude-opus-5", "messages": body["messages"]}))[0].1.clone();
        assert!(opus.contains("mid-conversation-tool-changes-2026-07-01"));
    }

    #[test]
    fn session_header_matches_metadata_user_id() {
        let (b, _) = prepare(&conn(), json!({"model": "claude-sonnet-5", "max_tokens": 10, "messages": [{"role": "user", "content": "halo"}]}));
        let h = headers(&conn(), "https://api.anthropic.com/v1/messages", "", "", &b);
        let sid = h.iter().find(|(k, _)| *k == "x-claude-code-session-id").unwrap().1.clone();
        let md: Value = serde_json::from_str(b["metadata"]["user_id"].as_str().unwrap()).unwrap();
        assert_eq!(md["session_id"], sid);
    }

    #[test]
    fn sanitize_drops_temperature_top_k_and_forced_choice() {
        let mut b = json!({"model": "m", "temperature": 0.2, "top_k": 5, "top_p": 0.7, "thinking": {"type": "enabled", "budget_tokens": 100}, "tool_choice": {"type": "tool", "name": "t", "disable_parallel_tool_use": true}});
        strip_unsupported(&mut b);
        sanitize(&mut b);
        assert!(b.get("temperature").is_none());
        assert!(b.get("top_k").is_none());
        assert!(b.get("top_p").is_none());
        assert_eq!(b["tool_choice"], json!({"type": "auto", "disable_parallel_tool_use": true}));
        assert_eq!(b["thinking"]["type"], "enabled");
    }

    #[test]
    fn native_claude_code_beta_is_kept() {
        let (b, _) = prepare(&conn(), json!({"model": "claude-sonnet-5", "max_tokens": 10, "messages": [{"role": "user", "content": "halo"}]}));
        let h = headers(&conn(), "https://api.anthropic.com/v1/messages", "claude-cli/2.1.337 (external, cli)", "claude-code-20250219,foo-2026-01-01", &b);
        let beta = &h.iter().find(|(k, _)| *k == "anthropic-beta").unwrap().1;
        assert!(beta.contains("foo-2026-01-01"), "beta klien asli diteruskan: {beta}");
        assert!(beta.contains("effort-2025-11-24"));
    }
}
