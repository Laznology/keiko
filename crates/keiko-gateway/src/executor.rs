//! Executor upstream: menyusun URL, header autentikasi dan body untuk tiap format
//! provider (padanan open-sse/executors/base.js dan default.js), plus refresh
//! token OAuth generik (grant `refresh_token`).

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

use keiko_core::catalog::ProviderDef;
use keiko_core::translate::{responses, Format};

use crate::claude;
use crate::codex;
use crate::state::{AppStateInner, Connection};
use crate::zed;

pub struct Target {
    pub url: String,
    pub headers: HeaderMap,
    pub body: Value,
}

fn trim(u: &str) -> &str {
    u.trim_end_matches('/')
}

/// URL endpoint upstream untuk format dan model tertentu.
pub fn endpoint_url(base: &str, fmt: &Format, model: &str, stream: bool) -> String {
    let b = trim(base);
    match fmt {
        Format::Openai => {
            if b.ends_with("/chat/completions") { b.to_string() } else { format!("{b}/chat/completions") }
        }
        Format::Ollama => {
            if let Some(host) = b.strip_suffix("/api/chat") {
                format!("{host}/v1/chat/completions")
            } else if b.ends_with("/chat/completions") {
                b.to_string()
            } else if b.ends_with("/v1") {
                format!("{b}/chat/completions")
            } else {
                format!("{b}/v1/chat/completions")
            }
        }
        Format::Claude => {
            if b.ends_with("/messages") {
                b.to_string()
            } else if b.ends_with("/v1") {
                format!("{b}/messages")
            } else {
                format!("{b}/v1/messages")
            }
        }
        Format::OpenaiResponses => {
            if b.ends_with("/responses") { b.to_string() } else { format!("{b}/responses") }
        }
        Format::Gemini => {
            let root = match b.find("/models") {
                Some(i) => b[..i + "/models".len()].to_string(),
                None => format!("{b}/models"),
            };
            if stream {
                format!("{root}/{model}:streamGenerateContent?alt=sse")
            } else {
                format!("{root}/{model}:generateContent")
            }
        }
        Format::Unsupported(_) => b.to_string(),
    }
}

/// Ganti path chat menjadi path endpoint lain (embeddings, images, audio) untuk provider OpenAI-compatible.
pub fn sibling_url(base: &str, path: &str) -> String {
    let b = trim(base);
    let root = b.strip_suffix("/chat/completions").or_else(|| b.strip_suffix("/responses")).unwrap_or(b);
    let root = root.strip_suffix("/api/chat").map(|h| format!("{h}/v1")).unwrap_or_else(|| root.to_string());
    format!("{}/{}", trim(&root), path.trim_start_matches('/'))
}

fn put(h: &mut HeaderMap, k: &str, v: &str) {
    if let (Ok(n), Ok(val)) = (HeaderName::from_bytes(k.to_lowercase().as_bytes()), HeaderValue::from_str(v)) {
        h.insert(n, val);
    }
}

/// Header autentikasi dan header tambahan provider/koneksi.
pub fn headers_for(provider: &ProviderDef, conn: Option<&Connection>, fmt: &Format, stream: bool) -> HeaderMap {
    let mut h = HeaderMap::new();
    put(&mut h, "content-type", "application/json");
    put(&mut h, "accept", if stream { "text/event-stream" } else { "application/json" });
    for (k, v) in &provider.headers {
        put(&mut h, k, v);
    }
    if *fmt == Format::Claude && !h.contains_key("anthropic-version") {
        put(&mut h, "anthropic-version", "2023-06-01");
    }
    if let Some(c) = conn {
        if let Some(secret) = c.secret.as_deref().filter(|s| !s.is_empty()) {
            match (fmt, c.auth_type.as_str()) {
                (Format::Claude, "apikey") => put(&mut h, "x-api-key", secret),
                (Format::Gemini, "apikey") => put(&mut h, "x-goog-api-key", secret),
                _ => put(&mut h, "authorization", &format!("Bearer {secret}")),
            }
        }
        for (k, v) in &c.extra_headers {
            put(&mut h, k, v);
        }
    }
    h
}

/// Susun target upstream lengkap.
pub struct ClientHints<'a> {
    pub user_agent: &'a str,
    pub anthropic_beta: &'a str,
}

impl Default for ClientHints<'_> {
    fn default() -> Self {
        ClientHints { user_agent: "", anthropic_beta: "" }
    }
}

pub fn build(provider: &ProviderDef, conn: Option<&Connection>, model: &str, mut body: Value, stream: bool, client: &ClientHints<'_>) -> Result<Target, String> {
    let fmt = provider.wire_format();
    if !fmt.is_supported_upstream() {
        return Err(format!("format upstream '{}' milik provider {} belum diporting ke Keiko", fmt.as_str(), provider.id));
    }
    let base = conn.and_then(|c| c.base_url_override.clone()).or_else(|| provider.base_url.clone()).ok_or_else(|| format!("provider {} tidak punya base URL", provider.id))?;
    match fmt {
        Format::Gemini => {
            if let Some(o) = body.as_object_mut() {
                o.remove("model");
                o.remove("stream");
            }
        }
        _ => {
            body["model"] = json!(model);
            if stream {
                body["stream"] = json!(true);
            } else if let Some(o) = body.as_object_mut() {
                o.remove("stream");
                o.remove("stream_options");
            }
        }
    }
    if stream && matches!(fmt, Format::Openai | Format::Ollama) {
        body["stream_options"] = json!({"include_usage": true});
    }
    if fmt == Format::Claude {
        if let Some(o) = body.as_object_mut() {
            o.remove("temperature");
        }
    }
    if provider.id == zed::PROVIDER {
        return zed::build_target(provider, conn, model, body);
    }
    let mut headers = headers_for(provider, conn, &fmt, stream);
    if provider.id == codex::PROVIDER {
        body = codex::prepare(model, body);
        for (k, v) in codex::headers(conn, &body) {
            put(&mut headers, k, &v);
        }
    }
    if provider.id == claude::PROVIDER {
        if let Some(c) = conn {
            let (prepared, _) = claude::prepare(c, body);
            body = prepared;
            for (k, v) in claude::headers(c, &base, client.user_agent, client.anthropic_beta, &body) {
                put(&mut headers, k, &v);
            }
        }
    }
    let mut url = endpoint_url(&base, &fmt, model, stream);
    if provider.id == claude::PROVIDER && !url.contains('?') {
        url.push_str("?beta=true");
    }
    Ok(Target { url, headers, body })
}

/// Baca respons non-stream. Backend yang selalu menjawab SSE (Codex) dirangkai jadi satu
/// objek Responses.
pub fn parse_body(bytes: &[u8]) -> Result<Value, String> {
    if let Ok(v) = serde_json::from_slice(bytes) {
        return Ok(v);
    }
    responses::collect_stream(bytes).unwrap_or_else(|| Err("respons upstream bukan JSON".into()))
}

impl AppStateInner {
    /// Refresh token OAuth bila hampir kedaluwarsa. Mengembalikan koneksi terbaru.
    pub async fn ensure_fresh(self: &Arc<Self>, conn: &Connection) -> Connection {
        let needs = conn.auth_type == "oauth"
            && conn.refresh_token.is_some()
            && conn.oauth_token_url.is_some()
            && conn.token_expires_at.map(|t| t < chrono::Utc::now() + chrono::Duration::seconds(60)).unwrap_or(false);
        if !needs {
            return conn.clone();
        }
        match self.refresh_oauth(conn).await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(connection = %conn.id, error = %e, "refresh token OAuth gagal");
                conn.clone()
            }
        }
    }

    /// Tukar refresh token. Berjalan di task sendiri: refresh token sekali pakai akan hilang
    /// bila klien memutus koneksi di tengah penukaran.
    pub async fn refresh_oauth(self: &Arc<Self>, conn: &Connection) -> anyhow::Result<Connection> {
        let (state, conn) = (self.clone(), conn.clone());
        tokio::spawn(async move { state.refresh_locked(&conn).await }).await?
    }

    /// Kunci baris koneksi supaya refresh token yang sama tidak dipakai dua kali;
    /// OpenAI mencabut seluruh sesi bila itu terjadi.
    async fn refresh_locked(&self, conn: &Connection) -> anyhow::Result<Connection> {
        let url = conn.oauth_token_url.clone().ok_or_else(|| anyhow::anyhow!("oauth_token_url kosong"))?;
        let mut tx = self.db.begin().await?;
        let (secret, refresh, expires): (Option<String>, Option<String>, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as("SELECT secret_enc, refresh_token_enc, token_expires_at FROM provider_connections WHERE id = $1 FOR UPDATE").bind(conn.id).fetch_one(&mut *tx).await?;
        let refresh = refresh.and_then(|r| self.crypto.decrypt(&r));
        if refresh != conn.refresh_token {
            let mut c = conn.clone();
            c.secret = secret.and_then(|s| self.crypto.decrypt(&s));
            c.refresh_token = refresh;
            c.token_expires_at = expires;
            return Ok(c);
        }
        let request = if conn.provider_id == claude::PROVIDER {
            self.http.post(&url).timeout(Duration::from_secs(30)).json(&claude::refresh_body(&conn.refresh_token.clone().unwrap_or_default()))
        } else {
            let mut form = vec![("grant_type", "refresh_token".to_string()), ("refresh_token", conn.refresh_token.clone().unwrap_or_default())];
            if let Some(cid) = &conn.oauth_client_id {
                form.push(("client_id", cid.clone()));
            }
            self.http.post(&url).timeout(Duration::from_secs(30)).form(&form)
        };
        let resp: Value = request.send().await?.error_for_status()?.json().await?;
        let access = resp.get("access_token").and_then(|v| v.as_str()).ok_or_else(|| anyhow::anyhow!("respons token tanpa access_token"))?.to_string();
        let refresh = resp.get("refresh_token").and_then(|v| v.as_str()).map(|s| s.to_string()).or(conn.refresh_token.clone());
        let exp = chrono::Utc::now() + chrono::Duration::seconds(resp.get("expires_in").and_then(|v| v.as_i64()).unwrap_or(3600));
        sqlx::query("UPDATE provider_connections SET secret_enc = $2, refresh_token_enc = $3, token_expires_at = $4 WHERE id = $1")
            .bind(conn.id)
            .bind(self.crypto.encrypt(&access))
            .bind(refresh.as_deref().map(|r| self.crypto.encrypt(r)))
            .bind(exp)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let _ = self.reload().await;
        let mut c = conn.clone();
        c.secret = Some(access);
        c.refresh_token = refresh;
        c.token_expires_at = Some(exp);
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(endpoint_url("https://api.x.com/v1/", &Format::Openai, "m", false), "https://api.x.com/v1/chat/completions");
        assert_eq!(endpoint_url("https://openrouter.ai/api/v1/chat/completions", &Format::Openai, "m", true), "https://openrouter.ai/api/v1/chat/completions");
        assert_eq!(endpoint_url("https://api.anthropic.com/v1/messages", &Format::Claude, "m", false), "https://api.anthropic.com/v1/messages");
        assert_eq!(endpoint_url("http://h:1", &Format::Claude, "m", false), "http://h:1/v1/messages");
        assert_eq!(endpoint_url("https://g/v1beta/models", &Format::Gemini, "gemini-2.5", true), "https://g/v1beta/models/gemini-2.5:streamGenerateContent?alt=sse");
        assert_eq!(endpoint_url("http://localhost:11434/api/chat", &Format::Ollama, "m", false), "http://localhost:11434/v1/chat/completions");
        assert_eq!(sibling_url("https://api.x.com/v1/chat/completions", "embeddings"), "https://api.x.com/v1/embeddings");
        assert_eq!(sibling_url("http://localhost:11434/api/chat", "embeddings"), "http://localhost:11434/v1/embeddings");
    }
}
