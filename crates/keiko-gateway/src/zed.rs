//! Login akun Zed (native-app sign-in dengan kunci RSA) dan jalur request ke
//! `cloud.zed.dev/completions`. Padanan `open-sse/shared/zedAuth.js`,
//! `open-sse/executors/zed.js` dan `src/lib/oauth/providers/zed.js` di 9router.
//!
//! Zed tidak memakai OAuth2: klien membuat pasangan kunci RSA-2048, membuka
//! `https://zed.dev/native_app_signin` dengan public key, lalu browser dialihkan ke
//! `http://127.0.0.1:<port>/?user_id=…&access_token=…` dengan token terenkripsi RSA.
//! Karena browser pengguna ada di komputer lain, alamat callback ditempel di dashboard,
//! sama seperti login ChatGPT dan Claude. Private key dibawa di dalam alur terenkripsi.
//!
//! Membuat request butuh dua lapis token: access token akun (panjang umur, disimpan
//! terenkripsi) menukar LLM token berumur 50 menit lewat `POST /client/llm_tokens`.
//! Endpoint `/completions` selalu menjawab NDJSON berisi event milik provider di balik
//! Zed (Anthropic, Google, OpenAI Responses atau xAI) sesuai `provider` wire.

use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use dashmap::DashMap;
use rsa::pkcs1::EncodeRsaPublicKey;
use rsa::pkcs1v15::Pkcs1v15Encrypt;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use uuid::Uuid;

use keiko_core::catalog::ProviderDef;
use keiko_core::sse::SseEvent;
use keiko_core::translate::{self, Format, StreamDecoder};
use keiko_core::usage::Usage;

use crate::auth::ApiError;
use crate::executor::Target;
use crate::state::{AppState, Connection};

pub const PROVIDER: &str = "zed";
pub const DEFAULT_NATIVE_PORT: u16 = 58443;
pub const HEADER_SYSTEM_ID: &str = "x-zed-system-id";
pub const HEADER_EXPIRED: &str = "x-zed-expired-token";
pub const HEADER_OUTDATED: &str = "x-zed-outdated-token";
pub const HEADER_SUPPORTS_STATUS: &str = "x-zed-client-supports-status-messages";
pub const HEADER_SUPPORTS_STREAM_ENDED: &str = "x-zed-client-supports-stream-ended-request-completion-status";
pub const HEADER_CLIENT_SUPPORTS_XAI: &str = "x-zed-client-supports-x-ai";
const ZED_VERSION: &str = "0.200.0";
const FLOW_MINUTES: i64 = 30;
/// LLM token Zed berlaku sekitar 50 menit; disimpan lebih pendek supaya tidak keburu mati.
const LLM_TOKEN_TTL: Duration = Duration::from_secs(50 * 60);

#[derive(Serialize, Deserialize)]
struct Flow {
    pem: String,
    system_id: String,
    user: Uuid,
    expires: i64,
}

/// Nilai `provider` wire untuk `POST /completions`; bukan nama tampilan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    Anthropic,
    OpenAi,
    Google,
    XAi,
}

impl Wire {
    pub fn as_str(&self) -> &'static str {
        match self {
            Wire::Anthropic => "anthropic",
            Wire::OpenAi => "open_ai",
            Wire::Google => "google",
            Wire::XAi => "x_ai",
        }
    }

    /// Format event stream yang dikirim Zed untuk provider ini.
    pub fn format(&self) -> Format {
        match self {
            Wire::Anthropic => Format::Claude,
            Wire::OpenAi => Format::OpenaiResponses,
            Wire::Google => Format::Gemini,
            Wire::XAi => Format::Openai,
        }
    }
}

/// Normalisasi nama provider dari katalog Zed (`anthropic`, `open_ai`, `google`, `x_ai`)
/// atau tebakan dari id model bila katalog tidak tersedia.
pub fn wire_provider(raw: Option<&str>, model: &str) -> Wire {
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("anthropic") => return Wire::Anthropic,
        Some("openai" | "open_ai") => return Wire::OpenAi,
        Some("google" | "gemini") => return Wire::Google,
        Some("xai" | "x_ai" | "x-ai") => return Wire::XAi,
        _ => {}
    }
    let m = model.to_lowercase();
    if m.contains("claude") {
        Wire::Anthropic
    } else if m.contains("gemini") {
        Wire::Google
    } else if m.contains("grok") || m.contains("xai") {
        Wire::XAi
    } else {
        Wire::OpenAi
    }
}

/// Provider wire untuk model pada koneksi ini: katalog live tersimpan di metadata koneksi
/// menang, lalu tebakan dari nama model.
pub fn wire_for(conn: &Connection, model: &str) -> Wire {
    let stored = conn.metadata.get("models").and_then(|m| m.as_array()).and_then(|a| a.iter().find(|m| m["id"].as_str() == Some(model))).and_then(|m| m["provider"].as_str());
    wire_provider(stored, model)
}

/// Data hasil login: access token panjang umur plus identitas akun.
pub struct Tokens {
    pub access: String,
    pub user_id: String,
    pub system_id: String,
    pub organization_id: String,
    pub email: Option<String>,
    pub name: Option<String>,
}

fn b64url(buf: &[u8]) -> String {
    URL_SAFE.encode(buf)
}

fn from_b64url(s: &str) -> Option<Vec<u8>> {
    let trimmed = s.trim().trim_end_matches('=');
    URL_SAFE_NO_PAD.decode(trimmed).ok()
}

/// Buat pasangan kunci RSA-2048 dan URL `native_app_signin`. Mengembalikan
/// `(url, private_key_pem, system_id)`. Berat di CPU; panggil lewat `spawn_blocking`.
pub fn new_auth(port: Option<u16>, user: Uuid) -> Result<(String, String, String), String> {
    let mut rng = rand::thread_rng();
    let private = RsaPrivateKey::new(&mut rng, 2048).map_err(|e| format!("gagal membuat kunci RSA: {e}"))?;
    let public = RsaPublicKey::from(&private);
    let der = public.to_pkcs1_der().map_err(|e| format!("kunci publik RSA tidak bisa di-encode: {e}"))?;
    let pem = private.to_pkcs8_pem(LineEnding::LF).map_err(|e| format!("kunci privat RSA tidak bisa di-encode: {e}"))?.to_string();
    let system_id = Uuid::new_v4().to_string();
    let native_port = port.unwrap_or(DEFAULT_NATIVE_PORT);
    let mut url = url::Url::parse("https://zed.dev/native_app_signin").map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("native_app_port", &native_port.to_string())
        .append_pair("native_app_public_key", &b64url(der.as_bytes()))
        .append_pair("system_id", &system_id);
    let _ = user;
    Ok((url.to_string(), pem, system_id))
}

/// Bungkus alur login terenkripsi untuk dikirim balik klien saat `finish`.
pub fn seal_flow(state: &AppState, user: Uuid, pem: &str, system_id: &str) -> String {
    let flow = Flow { pem: pem.to_string(), system_id: system_id.to_string(), user, expires: chrono::Utc::now().timestamp() + FLOW_MINUTES * 60 };
    state.crypto.encrypt(&json!(flow).to_string())
}

/// Mulai login: `(url, flow terenkripsi)`.
pub fn start(state: &AppState, user: Uuid, port: Option<u16>) -> Result<(String, String), ApiError> {
    let (url, pem, system_id) = new_auth(port, user).map_err(ApiError::bad)?;
    Ok((url, seal_flow(state, user, &pem, &system_id)))
}

/// Urai callback yang ditempel: alamat lengkap, query, JSON, atau `?user_id=…&access_token=…`.
fn parse_callback(raw: &str) -> Result<(String, String), ApiError> {
    let text = raw.trim();
    let missing = || ApiError::bad("alamat callback tidak memuat user_id dan access_token").with_code("oauth_no_code");
    if text.is_empty() {
        return Err(missing());
    }
    let data: Option<Value> = serde_json::from_str(text).ok();
    let pick = |map: &dyn Fn(&str) -> Option<String>| -> (Option<String>, Option<String>) {
        (map("user_id").or_else(|| map("userId")), map("access_token").or_else(|| map("accessToken")).or_else(|| map("token")))
    };
    let (user_id, token) = if let Some(v) = data {
        let m = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|s| s.to_string());
        pick(&m)
    } else {
        let query = match text.split_once('?') {
            Some((_, q)) => q,
            None => text.trim_start_matches('?'),
        };
        let query = query.split('#').next().unwrap_or("");
        let pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
        let m = |k: &str| pairs.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).filter(|v| !v.is_empty());
        pick(&m)
    };
    match (user_id.filter(|v| !v.is_empty()), token.filter(|v| !v.is_empty())) {
        (Some(u), Some(t)) => Ok((u, t)),
        _ => Err(missing()),
    }
}

/// Dekripsi access token yang dienkripsi RSA terhadap public key alur ini:
/// OAEP-SHA256 lebih dulu, lalu PKCS#1 v1.5 seperti 9router.
fn decrypt_token(encoded: &str, pem: &str) -> Result<String, ApiError> {
    let fail = || ApiError::bad("token Zed tidak bisa didekripsi; mulai login lagi").with_code("oauth_exchange_failed");
    let key = RsaPrivateKey::from_pkcs8_pem(pem).map_err(|_| fail())?;
    let cipher = from_b64url(encoded).ok_or_else(fail)?;
    if let Ok(pt) = key.decrypt(Oaep::new::<Sha256>(), &cipher) {
        return String::from_utf8(pt).map_err(|_| fail());
    }
    let pt = key.decrypt(Pkcs1v15Encrypt, &cipher).map_err(|_| fail())?;
    let text = String::from_utf8(pt).map_err(|_| fail())?;
    // Padding PKCS#1 v1.5 tidak terautentikasi; hasil salah kunci bisa berupa byte acak.
    if text.len() < 16 || !text.chars().all(|c| c.is_ascii_graphic() || matches!(c, '\r' | '\n' | '\t' | ' ')) {
        return Err(fail());
    }
    Ok(text)
}

fn user_auth(user_id: &str, access: &str) -> String {
    format!("{user_id} {access}")
}

fn apply_system_id(req: reqwest::RequestBuilder, system_id: &str) -> reqwest::RequestBuilder {
    if system_id.is_empty() {
        req
    } else {
        req.header(HEADER_SYSTEM_ID, system_id)
    }
}

fn cloud_base(state: &AppState) -> String {
    state.cfg.zed_base_url.trim_end_matches('/').to_string()
}

fn normalize_org(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a.first().and_then(|x| x.as_str()).map(str::to_string).unwrap_or_default(),
        Some(Value::Object(o)) => o.get("id").and_then(|x| x.as_str()).map(str::to_string).unwrap_or_default(),
        _ => String::new(),
    }
}

/// `GET /client/users/me`: organisasi bawaan, email dan nama.
async fn fetch_user(state: &AppState, conn: &Connection, access: &str, user_id: &str) -> Result<Value, String> {
    let req = state
        .http
        .get(format!("{}/client/users/me", cloud_base(state)))
        .header("accept", "application/json")
        .header("authorization", user_auth(user_id, access));
    let req = apply_system_id(req, conn.metadata.get("system_id").and_then(|v| v.as_str()).unwrap_or(""));
    let resp = req.timeout(Duration::from_secs(20)).send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Zed /client/users/me menjawab HTTP {}", status.as_u16()));
    }
    serde_json::from_str(&text).map_err(|_| "jawaban /client/users/me bukan JSON".to_string())
}

fn organization_from_user(info: &Value) -> String {
    let explicit = normalize_org(info.get("default_organization_id").or_else(|| info.get("defaultOrganizationId")));
    if !explicit.is_empty() {
        return explicit;
    }
    let orgs = info.get("organizations").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let org = orgs.iter().find(|o| o.get("is_personal").and_then(|v| v.as_bool()) == Some(true)).or_else(|| orgs.first());
    normalize_org(org)
}

/// Selesaikan login: periksa alur, dekripsi token, lalu baca identitas akun dari Zed.
pub async fn finish(state: &AppState, user: Uuid, sealed: &str, pasted: &str) -> Result<Tokens, ApiError> {
    let expired = || ApiError::bad("percobaan login sudah kedaluwarsa; mulai lagi").with_code("oauth_flow_expired");
    let flow: Flow = state.crypto.decrypt(sealed).and_then(|f| serde_json::from_str(&f).ok()).ok_or_else(expired)?;
    if flow.user != user || flow.expires < chrono::Utc::now().timestamp() {
        return Err(expired());
    }
    let (user_id, encrypted) = parse_callback(pasted)?;
    let access = decrypt_token(&encrypted, &flow.pem)?;
    let mut organization_id = String::new();
    let mut email = None;
    let mut name = None;
    let req = state.http.get(format!("{}/client/users/me", cloud_base(state))).header("accept", "application/json").header("authorization", user_auth(&user_id, &access));
    let req = apply_system_id(req, &flow.system_id);
    if let Ok(resp) = req.timeout(Duration::from_secs(20)).send().await {
        if resp.status().is_success() {
            if let Ok(info) = resp.json::<Value>().await {
                organization_id = organization_from_user(&info);
                email = info.get("email").and_then(|v| v.as_str()).map(str::to_string);
                name = ["name", "display_name", "displayName", "username"].iter().find_map(|k| info.get(*k).and_then(|v| v.as_str())).map(str::to_string);
            }
        }
    }
    Ok(Tokens { access, user_id, system_id: flow.system_id, organization_id, email, name })
}

// ---------------------------------------------------------------------------------------
// LLM token (berumur 50 menit) — disimpan di cache per koneksi.
// ---------------------------------------------------------------------------------------

static TOKENS: LazyLock<DashMap<String, (String, Instant)>> = LazyLock::new(DashMap::new);

fn token_key(conn: &Connection) -> String {
    let fp = hex::encode(Sha256::digest(conn.secret.as_deref().unwrap_or("").as_bytes()));
    format!("{}:{}", conn.id, &fp[..12])
}

/// Lupakan LLM token milik koneksi ini (misalnya setelah logout atau ganti akun).
pub fn forget(conn: &Connection) {
    TOKENS.remove(&token_key(conn));
}

/// `true` bila Zed menandai token LLM sudah kedaluwarsa atau usang.
pub fn token_expired(resp: &reqwest::Response) -> bool {
    resp.status().as_u16() == 401 || resp.headers().contains_key(HEADER_EXPIRED) || resp.headers().contains_key(HEADER_OUTDATED)
}

/// Ambil LLM token untuk koneksi Zed, dari cache bila masih segar atau mint baru lewat
/// `POST /client/llm_tokens`.
pub async fn llm_token(state: &AppState, conn: &Connection, force: bool) -> Result<String, String> {
    let access = conn.secret.as_deref().filter(|s| !s.is_empty()).ok_or_else(|| "koneksi Zed tidak punya access token".to_string())?;
    let key = token_key(conn);
    if !force {
        if let Some(e) = TOKENS.get(&key) {
            if e.1.elapsed() < LLM_TOKEN_TTL {
                return Ok(e.0.clone());
            }
        }
    }
    let user_id = conn.metadata.get("user_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("").to_string();
    if user_id.is_empty() {
        return Err("koneksi Zed tidak punya user_id; login ulang".into());
    }
    let mut org = conn.metadata.get("organization_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if org.is_empty() {
        let info = fetch_user(state, conn, access, &user_id).await?;
        org = organization_from_user(&info);
    }
    if org.is_empty() {
        return Err("akun Zed tidak punya organisasi".into());
    }
    let req = state
        .http
        .post(format!("{}/client/llm_tokens", cloud_base(state)))
        .header("accept", "application/json")
        .header("authorization", user_auth(&user_id, access))
        .json(&json!({"organization_id": org}));
    let req = apply_system_id(req, conn.metadata.get("system_id").and_then(|v| v.as_str()).unwrap_or(""));
    let resp = req.timeout(Duration::from_secs(20)).send().await.map_err(|e| format!("Zed tidak terjangkau: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Zed menolak permintaan token LLM (HTTP {})", status.as_u16()));
    }
    let data: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let token = match data.get("token") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(a)) => a.first().and_then(|x| x.as_str()).map(str::to_string),
        Some(Value::Object(o)) => o.get("value").and_then(|x| x.as_str()).map(str::to_string),
        _ => None,
    }
    .filter(|t| !t.is_empty())
    .ok_or_else(|| "Zed tidak mengembalikan LLM token".to_string())?;
    TOKENS.insert(key, (token.clone(), Instant::now()));
    Ok(token)
}

// ---------------------------------------------------------------------------------------
// Request shaping dan respons `/completions`.
// ---------------------------------------------------------------------------------------

/// Body `provider_request` sesuai provider wire. Masukan adalah body OpenAI Chat.
pub fn provider_request(wire: Wire, model: &str, body: &Value) -> Value {
    match wire {
        Wire::Anthropic => {
            let mut r = translate::claude::request_from_openai(body.clone());
            r["model"] = json!(model);
            r["stream"] = json!(true);
            r
        }
        Wire::Google => {
            let mut r = translate::gemini::request_from_openai(body.clone());
            if let Some(o) = r.as_object_mut() {
                // Backend Gemini Zed memakai kosakata safety Vertex, bukan enum Gemini publik.
                o.remove("safetySettings");
                o.insert("model".into(), json!(model));
            }
            r
        }
        Wire::OpenAi => {
            let mut r = translate::responses::request_from_openai(body.clone());
            r["model"] = json!(model);
            r["stream"] = json!(true);
            r["store"] = json!(false);
            r
        }
        Wire::XAi => {
            let mut r = body.clone();
            r["model"] = json!(model);
            r["stream"] = json!(true);
            if let Some(o) = r.as_object_mut() {
                o.remove("stream_options");
                o.remove("thread_id");
                o.remove("prompt_id");
            }
            r
        }
    }
}

/// Susun target `POST {cloud}/completions` dengan LLM token dari `conn.llm_token`.
pub fn build_target(provider: &ProviderDef, conn: Option<&Connection>, model: &str, body: Value) -> Result<Target, String> {
    let conn = conn.ok_or_else(|| "belum ada koneksi untuk provider zed".to_string())?;
    let token = conn.llm_token.as_deref().filter(|t| !t.is_empty()).ok_or_else(|| "token LLM Zed belum tersedia".to_string())?;
    let base = conn.base_url_override.clone().or_else(|| provider.base_url.clone()).unwrap_or_else(|| "https://cloud.zed.dev/completions".into());
    let base = base.trim_end_matches('/');
    let url = if base.ends_with("/completions") { base.to_string() } else { format!("{base}/completions") };
    let wire = wire_for(conn, model);
    let request = provider_request(wire, model, &body);
    let mut payload = json!({
        "thread_id": body.get("thread_id").and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| conn.id.to_string()),
        "provider": wire.as_str(),
        "model": model,
        "provider_request": request,
    });
    if let Some(pid) = body.get("prompt_id").filter(|v| !v.is_null()) {
        payload["prompt_id"] = pid.clone();
    }
    let mut headers = reqwest::header::HeaderMap::new();
    let put = |h: &mut reqwest::header::HeaderMap, k: &str, v: &str| {
        if let (Ok(n), Ok(val)) = (reqwest::header::HeaderName::from_bytes(k.as_bytes()), reqwest::header::HeaderValue::from_str(v)) {
            h.insert(n, val);
        }
    };
    put(&mut headers, "content-type", "application/json");
    put(&mut headers, "accept", "application/x-ndjson, text/event-stream, */*");
    put(&mut headers, "user-agent", "keiko/zed");
    put(&mut headers, "x-zed-version", ZED_VERSION);
    put(&mut headers, HEADER_SUPPORTS_STATUS, "true");
    put(&mut headers, HEADER_SUPPORTS_STREAM_ENDED, "true");
    put(&mut headers, "authorization", &format!("Bearer {token}"));
    for (k, v) in &provider.headers {
        put(&mut headers, k, v);
    }
    for (k, v) in &conn.extra_headers {
        put(&mut headers, k, v);
    }
    Ok(Target { url, headers, body: payload })
}

/// Satu baris NDJSON Zed: event provider, status, atau `[DONE]`.
enum Line {
    Event(Value),
    Done,
    Failed(String),
    Ignore,
}

fn unwrap_line(raw: &str) -> Line {
    let mut text = raw.trim();
    if text.is_empty() {
        return Line::Ignore;
    }
    if let Some(rest) = text.strip_prefix("data:") {
        text = rest.trim_start();
    }
    if text.is_empty() {
        return Line::Ignore;
    }
    if text == "[DONE]" {
        return Line::Done;
    }
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Line::Ignore;
    };
    if let Some(status) = v.get("status") {
        let ty = match status {
            Value::String(s) => s.clone(),
            Value::Object(o) => o.keys().next().cloned().unwrap_or_default(),
            _ => String::new(),
        };
        let failed_flag = matches!(status, Value::Object(o) if o.get("failed").is_some_and(|f| !f.is_null()));
        if ty == "failed" || failed_flag {
            let failed = status.get("failed").filter(|f| !f.is_null()).cloned().unwrap_or_else(|| match status {
                Value::Object(o) => o.get(&ty).cloned().unwrap_or_else(|| status.clone()),
                _ => status.clone(),
            });
            let msg = ["message", "error", "code"]
                .iter()
                .find_map(|k| failed.get(*k).and_then(|x| x.as_str()))
                .or_else(|| failed.as_str())
                .unwrap_or("permintaan gagal")
                .to_string();
            return Line::Failed(msg);
        }
        if ty == "stream_ended" {
            return Line::Done;
        }
        return Line::Ignore;
    }
    Line::Event(v.get("event").cloned().unwrap_or(v))
}

fn error_chunk(model: &str, message: &str) -> Value {
    json!({
        "id": format!("chatcmpl-zed-error-{}", chrono::Utc::now().timestamp_millis()),
        "object": "chat.completion.chunk",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{"index": 0, "delta": {"content": format!("[Zed error] {message}")}, "finish_reason": "stop"}],
    })
}

/// Pengurai stream NDJSON Zed → chunk OpenAI Chat.
pub struct Stream {
    buf: Vec<u8>,
    model: String,
    decoder: StreamDecoder,
    error: Option<String>,
    done: bool,
}

impl Stream {
    pub fn new(upstream_format: &Format, model: &str) -> Stream {
        Stream { buf: Vec::new(), model: model.to_string(), decoder: StreamDecoder::new(upstream_format, model), error: None, done: false }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn handle(&mut self, line: &str, out: &mut Vec<Value>) {
        if self.done {
            return;
        }
        match unwrap_line(line) {
            Line::Ignore => {}
            Line::Done => self.done = true,
            Line::Failed(msg) => {
                self.error = Some(msg.clone());
                out.push(error_chunk(&self.model, &msg));
                self.done = true;
            }
            Line::Event(event) => {
                out.extend(self.decoder.on_event(&SseEvent::data(event.to_string())));
            }
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Value> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(s) = line.strip_suffix('\n') {
                self.handle(s, &mut out);
            }
        }
        out
    }

    pub fn finish(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            let rest = String::from_utf8_lossy(&std::mem::take(&mut self.buf)).to_string();
            for line in rest.lines() {
                self.handle(line, &mut out);
            }
        }
        out
    }

    pub fn usage(&self) -> Usage {
        self.decoder.usage()
    }
}

/// Rangkai seluruh jawaban NDJSON menjadi satu respons OpenAI Chat (untuk klien non-stream).
pub fn collect(upstream_format: &Format, model: &str, bytes: &[u8]) -> Result<Value, String> {
    let mut stream = Stream::new(upstream_format, model);
    let mut chunks = stream.feed(bytes);
    chunks.extend(stream.finish());
    if let Some(e) = stream.error() {
        return Err(e.to_string());
    }
    if chunks.is_empty() {
        return Err("Zed tidak mengirim jawaban".into());
    }
    let mut resp = translate::chunks_to_response(&chunks);
    resp["model"] = json!(model);
    Ok(resp)
}

// ---------------------------------------------------------------------------------------
// Daftar model live per akun → custom_models dan metadata koneksi.
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveModel {
    pub id: String,
    pub provider: String,
    pub name: String,
    pub context: Option<i64>,
    pub max_output: Option<i64>,
}

fn model_id(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Array(a) => a.first().and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(str::to_string),
        Value::Object(o) => o.get("id").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(str::to_string),
        _ => None,
    }
}

/// Ambil katalog model Zed untuk koneksi ini. `force` melewati retry token kedaluwarsa.
pub async fn live_models(state: &AppState, conn: &Connection, force_token: bool) -> Result<Vec<LiveModel>, String> {
    let mut token = llm_token(state, conn, force_token).await?;
    for attempt in 0..2 {
        let req = state
            .http
            .get(format!("{}/models", cloud_base(state)))
            .header("accept", "application/json")
            .header(HEADER_CLIENT_SUPPORTS_XAI, "true")
            .header("authorization", format!("Bearer {token}"));
        let resp = req.timeout(Duration::from_secs(20)).send().await.map_err(|e| format!("Zed tidak terjangkau: {e}"))?;
        if attempt == 0 && token_expired(&resp) {
            token = llm_token(state, conn, true).await?;
            continue;
        }
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("Zed /models menjawab HTTP {}", status.as_u16()));
        }
        let data: Value = serde_json::from_str(&text).map_err(|_| "jawaban /models Zed bukan JSON".to_string())?;
        let raw = data.get("models").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let mut out = Vec::new();
        for m in raw {
            if m.get("is_disabled").and_then(|v| v.as_bool()) == Some(true) || m.get("isDisabled").and_then(|v| v.as_bool()) == Some(true) {
                continue;
            }
            let Some(id) = model_id(m.get("id").unwrap_or(&Value::Null)) else { continue };
            let raw_provider = m.get("provider").and_then(|v| v.as_str());
            let wire = wire_provider(raw_provider, &id);
            let name = ["display_name", "displayName"]
                .iter()
                .find_map(|k| m.get(*k).and_then(|v| v.as_str()))
                .unwrap_or(&id)
                .to_string();
            let context = ["max_token_count", "maxTokenCount"].iter().find_map(|k| m.get(*k).and_then(|v| v.as_i64()));
            let max_output = ["max_output_tokens", "maxOutputTokens"].iter().find_map(|k| m.get(*k).and_then(|v| v.as_i64()));
            out.push(LiveModel { id, provider: wire.as_str().to_string(), name, context, max_output });
        }
        return Ok(out);
    }
    Err("Zed menolak token LLM".into())
}

/// Ambil katalog live lalu simpan ke `custom_models` dan metadata koneksi, kemudian muat
/// ulang runtime. Mengembalikan jumlah model.
pub async fn sync_models(state: &AppState, conn: &Connection) -> Result<usize, String> {
    let models = live_models(state, conn, false).await?;
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    let mut tx = state.db.begin().await.map_err(|e| e.to_string())?;
    for m in &models {
        sqlx::query("INSERT INTO custom_models (provider_id, model_id, display_name, kind, context_window) VALUES ($1,$2,$3,'llm',$4) ON CONFLICT (provider_id, model_id) DO UPDATE SET display_name = EXCLUDED.display_name, context_window = EXCLUDED.context_window")
            .bind(PROVIDER)
            .bind(&m.id)
            .bind(&m.name)
            .bind(m.context)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }
    let _ = &ids;
    let wire_map: Vec<Value> = models.iter().map(|m| json!({"id": m.id, "provider": m.provider})).collect();
    let patch = json!({"models": wire_map, "models_at": chrono::Utc::now().to_rfc3339()});
    sqlx::query("UPDATE provider_connections SET metadata = metadata || $2::jsonb WHERE id = $1")
        .bind(conn.id)
        .bind(patch)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    state.reload().await.map_err(|e| e.to_string())?;
    Ok(models.len())
}

/// JSON-encoded `user_id`/`system_id`/`organization_id`/`email` untuk kolom metadata.
pub fn metadata_json(t: &Tokens) -> Value {
    json!({
        "user_id": t.user_id,
        "system_id": t.system_id,
        "organization_id": t.organization_id,
        "email": t.email,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1::DecodeRsaPublicKey;

    fn encrypt_callback(public_key_b64: &str, plaintext: &str) -> String {
        let der = URL_SAFE.decode(public_key_b64).unwrap();
        let public = RsaPublicKey::from_pkcs1_der(&der).unwrap();
        let mut rng = rand::thread_rng();
        let enc = public.encrypt(&mut rng, Oaep::new::<Sha256>(), plaintext.as_bytes()).unwrap();
        URL_SAFE_NO_PAD.encode(enc)
    }

    #[test]
    fn native_auth_builds_url_and_decrypts_callback() {
        let (url, pem, system_id) = new_auth(Some(58443), Uuid::nil()).unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("zed.dev"));
        assert_eq!(parsed.path(), "/native_app_signin");
        let q: std::collections::HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        assert_eq!(q["native_app_port"], "58443");
        assert_eq!(q["system_id"], system_id);
        let enc = encrypt_callback(&q["native_app_public_key"], "token-abc-123456");
        assert_eq!(decrypt_token(&enc, &pem).unwrap(), "token-abc-123456");
        // Format PKCS#1 v1.5 juga diterima.
        let der = URL_SAFE.decode(&q["native_app_public_key"]).unwrap();
        let public = RsaPublicKey::from_pkcs1_der(&der).unwrap();
        let enc = URL_SAFE_NO_PAD.encode(public.encrypt(&mut rand::thread_rng(), Pkcs1v15Encrypt, b"token-pkcs1v15-xyz").unwrap());
        assert_eq!(decrypt_token(&enc, &pem).unwrap(), "token-pkcs1v15-xyz");
        // Kunci lain tidak bisa.
        let (_, other_pem, _) = new_auth(None, Uuid::nil()).unwrap();
        assert!(decrypt_token(&URL_SAFE_NO_PAD.encode(public.encrypt(&mut rand::thread_rng(), Oaep::new::<Sha256>(), b"x").unwrap()), &other_pem).is_err());
    }

    #[test]
    fn callback_accepts_url_query_json_and_rejects_missing() {
        let ok = "^user-1^tok-1";
        for raw in [
            format!("http://127.0.0.1:58443/?user_id=user-1&access_token={}", ok.replace('^', "%5E")),
            "user_id=user-1&access_token=tok-1".to_string(),
            "?user_id=user-1&access_token=tok-1".to_string(),
            json!({"userId": "user-1", "accessToken": "tok-1"}).to_string(),
        ] {
            let (u, t) = parse_callback(&raw).unwrap();
            assert_eq!((u.as_str(), t.as_str()), ("user-1", "tok-1"), "{raw}");
        }
        assert!(parse_callback("").is_err());
        assert!(parse_callback("http://127.0.0.1:58443/?user_id=only").is_err());
        assert!(parse_callback("http://127.0.0.1:58443/").is_err());
    }

    #[test]
    fn wire_names_follow_catalog_and_model_family() {
        assert_eq!(wire_provider(Some("Anthropic"), "x"), Wire::Anthropic);
        assert_eq!(wire_provider(Some("open_ai"), "x"), Wire::OpenAi);
        assert_eq!(wire_provider(Some("OpenAi"), "x"), Wire::OpenAi);
        assert_eq!(wire_provider(Some("Gemini"), "x"), Wire::Google);
        assert_eq!(wire_provider(Some("XAi"), "x"), Wire::XAi);
        assert_eq!(wire_provider(None, "claude-opus-x"), Wire::Anthropic);
        assert_eq!(wire_provider(None, "gemini-3-x"), Wire::Google);
        assert_eq!(wire_provider(None, "grok-4-x"), Wire::XAi);
        assert_eq!(wire_provider(None, "gpt-6-x"), Wire::OpenAi);
    }

    #[test]
    fn provider_requests_shape_per_wire() {
        let body = json!({"model": "m", "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": null, "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "ls", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "c1", "content": "ok"}
        ], "tools": [{"type": "function", "function": {"name": "ls", "parameters": {"type": "object"}}}]});
        let claude = provider_request(Wire::Anthropic, "claude-x", &body);
        assert_eq!(claude["model"], "claude-x");
        assert_eq!(claude["stream"], true);
        let tool_results: Vec<&Value> = claude["messages"].as_array().unwrap().iter().flat_map(|m| m["content"].as_array().into_iter().flatten()).filter(|b| b["type"] == "tool_result").collect();
        assert!(!tool_results.is_empty());
        for b in tool_results {
            assert_eq!(b["is_error"], false, "Zed mensyaratkan is_error");
        }
        let gemini = provider_request(Wire::Google, "gemini-x", &body);
        assert!(gemini.get("safetySettings").is_none());
        assert_eq!(gemini["model"], "gemini-x");
        assert!(gemini.get("contents").is_some());
        let responses = provider_request(Wire::OpenAi, "gpt-x", &body);
        assert_eq!(responses["input"][0]["type"], "message");
        assert_eq!(responses["store"], false);
        assert_eq!(responses["stream"], true);
        let xai = provider_request(Wire::XAi, "grok-x", &body);
        assert_eq!(xai["model"], "grok-x");
        assert_eq!(xai["stream"], true);
        assert_eq!(xai["messages"], body["messages"]);
    }

    #[test]
    fn ndjson_stream_decodes_anthropic_and_reports_failed_status() {
        let evs = [
            json!({"event": {"type": "message_start", "message": {"id": "msg_1", "model": "claude-x", "usage": {"input_tokens": 4, "output_tokens": 1}}}}),
            json!({"event": {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}}),
            json!({"event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hai"}}}),
            json!({"event": {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 2}}}),
            json!({"event": {"type": "message_stop"}}),
            json!({"status": "stream_ended"}),
        ];
        let bytes: String = evs.iter().map(|e| format!("{e}\n")).collect::<String>() + "[DONE]\n";
        let resp = collect(&Format::Claude, "claude-x", bytes.as_bytes()).unwrap();
        assert_eq!(resp["choices"][0]["message"]["content"], "Hai");
        assert_eq!(resp["usage"]["prompt_tokens"], 4);
        assert_eq!(resp["usage"]["completion_tokens"], 2);

        let failed = "{\"status\":{\"failed\":{\"message\":\"trial_blocked\"}}}\n";
        let err = collect(&Format::Claude, "claude-x", failed.as_bytes()).unwrap_err();
        assert_eq!(err, "trial_blocked");
    }

    #[test]
    fn ndjson_stream_decodes_responses_gemini_and_xai() {
        let resp_bytes = concat!(
            "{\"event\":{\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}}\n",
            "{\"event\":{\"type\":\"response.output_text.delta\",\"delta\":\"Halo\"}}\n",
            "{\"event\":{\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":3,\"output_tokens\":2}}}}\n"
        );
        let v = collect(&Format::OpenaiResponses, "gpt-x", resp_bytes.as_bytes()).unwrap();
        assert_eq!(v["choices"][0]["message"]["content"], "Halo");
        assert_eq!(v["usage"]["prompt_tokens"], 3);

        let gem = concat!(
            "{\"event\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hai\"}]}}],\"usageMetadata\":{\"promptTokenCount\":5}}}\n",
            "{\"event\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":5,\"candidatesTokenCount\":2}}}\n"
        );
        let v = collect(&Format::Gemini, "gemini-x", gem.as_bytes()).unwrap();
        assert_eq!(v["choices"][0]["message"]["content"], "Hai!");
        assert_eq!(v["usage"]["prompt_tokens"], 5);

        let xai = concat!(
            "{\"event\":{\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"grok-x\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Yo\"},\"finish_reason\":null}]}}\n",
            "{\"event\":{\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"grok-x\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}}\n"
        );
        let v = collect(&Format::Openai, "grok-x", xai.as_bytes()).unwrap();
        assert_eq!(v["choices"][0]["message"]["content"], "Yo");
    }
}
