//! Login ChatGPT (OAuth authorization code + PKCE milik Codex CLI) dan penyesuaian
//! request untuk backend Codex. Padanan `providers/registry/codex.js` dan
//! `executors/codex.js` di 9router.
//!
//! OpenAI hanya menerima redirect ke `http://localhost:1455/auth/callback` untuk klien ini,
//! yaitu komputer pengguna, bukan gateway. Karena itu pengguna menempel alamat callback
//! ke dashboard. State alur dititipkan ke klien dalam bentuk terenkripsi, jadi gateway
//! tidak menyimpan apa pun dan `finish` boleh dilayani replika lain.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::time::Duration;
use uuid::Uuid;

use crate::auth::ApiError;
use crate::crypto::random_token;
use crate::state::{AppState, Connection};

pub const PROVIDER: &str = "codex";
pub const ACCOUNT_HEADER: &str = "chatgpt-account-id";
pub const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const SCOPE: &str = "openid profile email offline_access";
/// Backend menolak model baru bila versi klien terlalu lama.
pub(crate) const CLI_VERSION: &str = "0.177.1";
const FLOW_MINUTES: i64 = 30;
const DEFAULT_INSTRUCTIONS: &str = "You are a helpful assistant.";

/// Model yang menerima tool dan instruksi sebagai awalan `input`.
const LITE_MODELS: &[&str] = &["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.1-sol", "gpt-6.1-terra", "gpt-6-sol", "gpt-6-luna"];
const ALLOWED_FIELDS: &[&str] = &["model", "input", "instructions", "tools", "tool_choice", "stream", "store", "reasoning", "service_tier", "include", "prompt_cache_key", "client_metadata", "text", "parallel_tool_calls"];

#[derive(Serialize, Deserialize)]
struct Flow {
    verifier: String,
    state: String,
    user: Uuid,
    expires: i64,
}

pub fn token_url(state: &AppState) -> String {
    format!("{}/oauth/token", state.cfg.openai_auth_url)
}

/// Mulai login: (alamat halaman login, alur terenkripsi untuk dikirim balik saat selesai).
pub fn start(state: &AppState, user: Uuid) -> (String, String) {
    let flow = Flow { verifier: random_token(48), state: random_token(24), user, expires: chrono::Utc::now().timestamp() + FLOW_MINUTES * 60 };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", CLIENT_ID)
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("scope", SCOPE)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("id_token_add_organizations", "true")
        .append_pair("codex_cli_simplified_flow", "true")
        .append_pair("originator", "codex_cli_rs")
        .append_pair("state", &flow.state)
        .finish()
        .replace('+', "%20");
    let sealed = state.crypto.encrypt(&json!(flow).to_string());
    (format!("{}/oauth/authorize?{query}", state.cfg.openai_auth_url), sealed)
}

/// Ambil code dari tempelan: alamat callback lengkap, query-nya saja, atau code polos.
/// Code polos aman tanpa state karena PKCE mengikatnya ke alur ini.
fn read_callback(pasted: &str, expected_state: &str) -> Result<String, ApiError> {
    let text = pasted.trim();
    let missing = || ApiError::bad("alamat itu tidak memuat kode login").with_code("oauth_no_code");
    if text.is_empty() {
        return Err(missing());
    }
    if !text.contains('=') && !text.contains('/') {
        return Ok(text.to_string());
    }
    let query = text.split_once('?').map(|(_, q)| q).unwrap_or(text);
    let query = query.split('#').next().unwrap_or("");
    let get = |name: &str| url::form_urlencoded::parse(query.as_bytes()).find(|(k, _)| k == name).map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty());
    if get("error").is_some() {
        return Err(ApiError::bad("login dibatalkan atau ditolak OpenAI").with_code("oauth_denied"));
    }
    let code = get("code").ok_or_else(missing)?;
    if get("state").is_some_and(|s| s != expected_state) {
        return Err(ApiError::bad("alamat itu berasal dari percobaan login lain").with_code("oauth_state_mismatch"));
    }
    Ok(code)
}

pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub email: Option<String>,
    pub account_id: Option<String>,
}

/// Isi JWT tanpa verifikasi tanda tangan. Hanya untuk token yang baru diterima langsung
/// dari endpoint token lewat TLS.
fn jwt_payload(token: &str) -> Value {
    token.split('.').nth(1).and_then(|p| URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// Selesaikan login: periksa alur, lalu tukar code dengan token.
pub async fn finish(state: &AppState, user: Uuid, sealed: &str, pasted: &str) -> Result<Tokens, ApiError> {
    let expired = || ApiError::bad("percobaan login sudah kedaluwarsa; mulai lagi").with_code("oauth_flow_expired");
    let flow: Flow = state.crypto.decrypt(sealed).and_then(|f| serde_json::from_str(&f).ok()).ok_or_else(expired)?;
    if flow.user != user || flow.expires < chrono::Utc::now().timestamp() {
        return Err(expired());
    }
    let code = read_callback(pasted, &flow.state)?;
    let form = [("grant_type", "authorization_code"), ("client_id", CLIENT_ID), ("code", code.as_str()), ("redirect_uri", REDIRECT_URI), ("code_verifier", flow.verifier.as_str())];
    let resp = state.http.post(token_url(state)).timeout(Duration::from_secs(30)).form(&form).send().await.map_err(|e| {
        tracing::warn!(error = %e, "endpoint token OpenAI tidak terjangkau");
        ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "gateway tidak bisa menghubungi OpenAI").with_code("oauth_unreachable")
    })?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let access = body.get("access_token").and_then(|v| v.as_str()).filter(|_| status.is_success());
    let Some(access) = access else {
        let reason = body.pointer("/error/message").or_else(|| body.get("error_description")).or_else(|| body.get("error")).and_then(|v| v.as_str()).unwrap_or("tanpa keterangan");
        tracing::warn!(%status, reason, "OpenAI menolak kode login");
        return Err(ApiError::bad("OpenAI menolak kode login itu").with_code("oauth_exchange_failed"));
    };
    let id = jwt_payload(body.get("id_token").and_then(|v| v.as_str()).unwrap_or(""));
    let at = jwt_payload(access);
    let account = |p: &Value| p.get("https://api.openai.com/auth").and_then(|a| a.get("chatgpt_account_id")).and_then(|v| v.as_str()).map(str::to_string);
    Ok(Tokens {
        access: access.to_string(),
        refresh: body.get("refresh_token").and_then(|v| v.as_str()).map(str::to_string),
        expires_at: chrono::Utc::now() + chrono::Duration::seconds(body.get("expires_in").and_then(|v| v.as_i64()).unwrap_or(3600)),
        email: id.get("email").and_then(|v| v.as_str()).map(str::to_string),
        account_id: account(&id).or_else(|| account(&at)),
    })
}

/// Header identitas klien yang diminta backend Codex.
pub fn headers(conn: Option<&Connection>, body: &Value) -> Vec<(&'static str, String)> {
    let session = body.get("prompt_cache_key").and_then(|v| v.as_str()).map(str::to_string).or_else(|| conn.map(|c| c.id.to_string())).unwrap_or_default();
    let mut h = vec![("accept", "text/event-stream".into()), ("version", CLI_VERSION.into()), ("user-agent", format!("codex_cli_rs/{CLI_VERSION}")), ("session_id", session)];
    if is_lite(body) {
        h.push(("x-openai-internal-codex-responses-lite", "true".into()));
    }
    h
}

fn has_web_search(body: &Value) -> bool {
    body.get("tools").and_then(|t| t.as_array()).is_some_and(|t| t.iter().any(|x| x["type"] == "web_search"))
}

/// Model lite tetap memakai bentuk biasa bila ada pencarian web bawaan.
fn is_lite(body: &Value) -> bool {
    body.get("model").and_then(|m| m.as_str()).is_some_and(|m| LITE_MODELS.contains(&m)) && !has_web_search(body)
}

static META: LazyLock<keiko_core::meta::MetaTable> = LazyLock::new(keiko_core::meta::MetaTable::embedded);

/// `true` bila daftar model Codex dari OpenAI (`codex-rs/models-manager/models.json`)
/// mencantumkan `max` untuk model ini. Model yang tidak ada di daftar itu memakai aturan
/// lama: `max` hanya untuk model lite.
fn codex_lists_max(model: &str) -> bool {
    [model, upstream_model(model)].iter().filter_map(|m| META.exact(PROVIDER, m)).any(|m| {
        m.src.get("reasoning").is_some_and(|s| s.starts_with("codex-models:")) && m.reasoning.as_ref().is_some_and(|r| r.levels.iter().any(|l| l == "max"))
    })
}

/// Level reasoning yang benar-benar sampai ke backend Codex untuk model ini, dari level
/// yang diterima model menurut metadata. Ini aturan yang sama dengan [`prepare`] pada
/// permintaan tanpa pencarian web: model lite tidak bisa `none` atau `minimal` (jadi
/// `low`), dan `max` menjadi `xhigh` untuk model yang tidak lite dan tidak tercantum
/// menerima `max` di daftar model Codex.
pub fn accepted_levels(model: &str, levels: &[String]) -> Vec<String> {
    let lite = LITE_MODELS.contains(&upstream_model(model));
    let takes_max = lite || codex_lists_max(model);
    let mut out: Vec<String> = levels
        .iter()
        .map(|l| match l.as_str() {
            "none" | "minimal" if lite => "low".to_string(),
            "max" if !takes_max => "xhigh".to_string(),
            l => l.to_string(),
        })
        .collect();
    let order = keiko_core::reasoning::ORDER;
    out.sort_by_key(|l| order.iter().position(|o| o == l));
    out.dedup();
    out
}

fn upstream_model(model: &str) -> &str {
    let m = model.strip_suffix("[1m]").unwrap_or(model);
    if m == "codex-auto-review" { m } else { m.strip_suffix("-review").unwrap_or(m) }
}

/// Ubah body Responses supaya diterima backend Codex: selalu stream, tanpa penyimpanan,
/// dan hanya field yang dikenal.
pub fn prepare(model: &str, mut body: Value) -> Value {
    body["model"] = json!(upstream_model(model));
    let lite = is_lite(&body);

    let mut input = match body["input"].take() {
        Value::String(s) if !s.is_empty() => vec![json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": s}]})],
        Value::Array(a) => a,
        _ => vec![],
    };
    input.retain(|i| i["type"] != "item_reference");
    for item in &mut input {
        if item["role"] == "system" {
            item["role"] = json!("developer");
        }
        if item["type"] == "reasoning" {
            continue;
        }
        if let Some(o) = item.as_object_mut() {
            o.remove("id");
        }
    }
    if input.is_empty() {
        input.push(json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "..."}]}));
    }

    let instructions = body.get("instructions").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).unwrap_or(DEFAULT_INSTRUCTIONS).to_string();
    let effort = body.pointer("/reasoning/effort").or_else(|| body.get("reasoning_effort")).and_then(|v| v.as_str()).unwrap_or("medium");
    let effort = match effort {
        "none" | "minimal" if lite => "low",
        "max" if !lite && !codex_lists_max(model) => "xhigh",
        e => e,
    }
    .to_string();
    if effort != "none" {
        let mut include = body.get("include").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if !include.iter().any(|i| i == "reasoning.encrypted_content") {
            include.push(json!("reasoning.encrypted_content"));
        }
        body["include"] = json!(include);
    }
    if lite {
        if !input.iter().any(|i| i["type"] == "additional_tools") {
            let tools = body.get("tools").filter(|t| t.is_array()).cloned().unwrap_or(json!([]));
            input.splice(0..0, [json!({"type": "additional_tools", "role": "developer", "tools": tools}), json!({"type": "message", "role": "developer", "content": [{"type": "input_text", "text": instructions}]})]);
        }
        body["instructions"] = json!("");
        body["tools"] = Value::Null;
        if !body.get("tool_choice").is_some_and(|t| !t.is_null()) {
            body["tool_choice"] = json!("auto");
        }
        body["parallel_tool_calls"] = json!(false);
        body["reasoning"] = json!({"effort": effort, "context": "all_turns"});
    } else {
        body["instructions"] = json!(instructions);
        body["reasoning"] = json!({"effort": effort, "summary": "auto"});
    }
    body["input"] = json!(input);
    body["stream"] = json!(true);
    body["store"] = json!(false);
    if let Some(o) = body.as_object_mut() {
        o.retain(|k, _| ALLOWED_FIELDS.contains(&k.as_str()));
        match o.get("service_tier").and_then(|v| v.as_str()) {
            Some("priority") | None => {}
            Some("fast") => {
                o.insert("service_tier".into(), json!("priority"));
            }
            Some(_) => {
                o.remove("service_tier");
            }
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_accepts_url_query_and_bare_code() {
        let code = |s: &str| read_callback(s, "st").map_err(|e| e.code.unwrap());
        assert_eq!(code(" http://localhost:1455/auth/callback?code=ac_1%2B2&scope=openid&state=st \n").unwrap(), "ac_1+2");
        assert_eq!(code("code=ac_1&state=st").unwrap(), "ac_1");
        assert_eq!(code("ac_1.xyz").unwrap(), "ac_1.xyz");
        assert_eq!(code("http://localhost:1455/auth/callback?code=ac_1&state=lain"), Err("oauth_state_mismatch"));
        assert_eq!(code("http://localhost:1455/auth/callback?error=access_denied&state=st"), Err("oauth_denied"));
        assert_eq!(code("http://localhost:1455/auth/callback"), Err("oauth_no_code"));
        assert_eq!(code("  "), Err("oauth_no_code"));
    }

    #[test]
    fn body_for_regular_model() {
        let b = prepare("gpt-5.6-sol-review", json!({"model": "x", "input": "halo", "temperature": 0.2, "max_output_tokens": 5, "store": true, "service_tier": "fast"}));
        assert_eq!(b["model"], "gpt-5.6-sol");
        assert_eq!(b["input"][0]["content"][0]["text"], "halo");
        assert_eq!(b["instructions"], DEFAULT_INSTRUCTIONS);
        assert_eq!((b["stream"].clone(), b["store"].clone()), (json!(true), json!(false)));
        assert_eq!(b["service_tier"], "priority");
        assert!(b.get("temperature").is_none() && b.get("max_output_tokens").is_none());
    }

    #[test]
    fn body_for_lite_model_moves_tools_and_instructions_into_input() {
        let tools = json!([{"type": "function", "name": "cari", "parameters": {"type": "object"}}]);
        let b = prepare("gpt-6-sol[1m]", json!({"instructions": "singkat", "tools": tools, "reasoning": {"effort": "none"}, "input": [{"type": "message", "id": "msg_1", "role": "system", "content": []}, {"type": "item_reference", "id": "rs_1"}]}));
        assert_eq!(b["model"], "gpt-6-sol");
        assert_eq!(b["input"][0]["tools"], tools);
        assert_eq!(b["input"][1]["content"][0]["text"], "singkat");
        assert_eq!(b["input"][2]["role"], "developer");
        assert!(b["input"][2].get("id").is_none());
        assert_eq!(b["input"].as_array().unwrap().len(), 3);
        assert_eq!(b["reasoning"]["effort"], "low");
        assert!(headers(None, &b).iter().any(|h| h.0.ends_with("responses-lite")));
    }

    #[test]
    fn listed_levels_match_what_prepare_sends() {
        let all: Vec<String> = ["none", "low", "medium", "high", "xhigh", "max"].iter().map(|s| s.to_string()).collect();
        assert_eq!(accepted_levels("gpt-6.3-astra[1m]", &all), ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(accepted_levels("gpt-6-astra", &all), ["none", "low", "medium", "high", "xhigh", "max"], "daftar Codex mencantumkan max untuk gpt-6-astra");
        assert_eq!(accepted_levels("gpt-5.5", &all), ["none", "low", "medium", "high", "xhigh"], "model di luar daftar Codex memakai aturan lama");
        for (model, level) in [("gpt-6.3-astra", "none"), ("gpt-5.5", "max"), ("gpt-5.5", "xhigh"), ("gpt-6-luna", "max"), ("gpt-6-astra[1m]", "max")] {
            let b = prepare(model, json!({"reasoning": {"effort": level}, "input": "x"}));
            let sent = b["reasoning"]["effort"].as_str().unwrap().to_string();
            assert!(accepted_levels(model, &all).contains(&sent), "{model} {level} -> {sent}");
        }
        assert_eq!(prepare("gpt-6-astra", json!({"reasoning": {"effort": "max"}, "input": "x"}))["reasoning"]["effort"], "max");
    }
}
