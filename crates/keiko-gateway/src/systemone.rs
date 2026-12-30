//! System One: model keputusan (Clef, Jev, Drex, v1m) yang menerima `state` dan
//! `questions` atau `fields`, lalu menjawab JSON apa adanya. Padanan
//! `open-sse/handlers/systemoneCore.js` di 9router.

use serde_json::{json, Value};

use crate::state::Connection;

/// Path endpoint di gateway dan nama mode passthrough-nya.
pub const PATH: &str = "systemone";

/// Alamat System One per provider. `{model}` diganti id model.
const LANES: &[(&str, &str)] = &[
    ("cloudflare-ai", "https://api.cloudflare.com/client/v4/accounts/{accountId}/ai/run/{model}"),
    ("nace", "https://console.nace.ai/v1/systemone"),
    ("ollama", "https://ollama.com/v1/systemone"),
    ("ollama-local", "http://localhost:11434/v1/systemone"),
    ("opencode", "https://opencode.ai/zen/v1/systemone"),
    ("opencode-go", "https://opencode.ai/inference/go/systemone/v1/systemone"),
    ("opencode-zen", "https://opencode.ai/zen/v1/systemone"),
    ("openrouter", "https://openrouter.ai/api/v1/systemone"),
    ("v1m", "https://v1m.ir/v1/systemone"),
];

/// `true` bila provider punya jalur System One.
pub fn supports(provider: &str) -> bool {
    LANES.iter().any(|(p, _)| *p == provider)
}

/// URL tujuan. Base URL koneksi menggantikan host bawaan: untuk Cloudflare isinya
/// `…/accounts/<id>/ai/run`, untuk provider lain host dengan atau tanpa `/v1/systemone`.
pub fn url(provider: &str, conn: Option<&Connection>, model: &str) -> Result<String, String> {
    let lane = LANES.iter().find(|(p, _)| *p == provider).map(|(_, u)| *u).ok_or_else(|| format!("provider {provider} tidak mendukung System One"))?;
    let base = match conn.and_then(|c| c.base_url_override.as_deref()).map(|b| b.trim_end_matches('/')).filter(|b| !b.is_empty()) {
        Some(b) if lane.contains("{model}") => format!("{b}/{{model}}"),
        Some(b) if b.ends_with("/v1/systemone") => b.to_string(),
        Some(b) => format!("{}/v1/systemone", b.strip_suffix("/v1").unwrap_or(b)),
        None => lane.to_string(),
    };
    if base.contains("{accountId}") {
        return Err(format!("isi base URL koneksi {provider} dengan https://api.cloudflare.com/client/v4/accounts/<account id>/ai/run"));
    }
    Ok(base.replace("{model}", model))
}

/// Periksa body di batas kepercayaan; detail skema pertanyaan urusan upstream.
pub fn validate(body: &Value) -> Result<(), &'static str> {
    if body.get("state").is_none_or(|s| s.is_null()) {
        return Err("field 'state' wajib diisi");
    }
    if !body.get("questions").is_some_and(|q| q.is_object()) && !body.get("fields").is_some_and(|f| f.is_object()) {
        return Err("isi 'questions' atau 'fields' berupa objek");
    }
    Ok(())
}

/// Body upstream: sama dengan body klien, dengan id model upstream.
pub fn body(client: &Value, model: &str) -> Value {
    let mut b = client.clone();
    b["model"] = json!(model);
    b
}

/// Cloudflare membungkus jawaban dalam `{ result }`; klien System One menerima isinya.
pub fn unwrap(v: Value) -> Value {
    if v.get("answers").is_none() && v.pointer("/result/answers").is_some() {
        v["result"].clone()
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(base: Option<&str>) -> Connection {
        Connection { id: uuid::Uuid::nil(), provider_id: "x".into(), name: "x".into(), auth_type: "apikey".into(), secret: None, refresh_token: None, token_expires_at: None, oauth_token_url: None, oauth_client_id: None, base_url_override: base.map(str::to_string), extra_headers: Default::default(), proxy_url: None, priority: 1, metadata: serde_json::json!({}), llm_token: None }
    }

    #[test]
    fn urls_join_overrides_without_doubling_the_path() {
        assert_eq!(url("openrouter", None, "m").unwrap(), "https://openrouter.ai/api/v1/systemone");
        assert_eq!(url("ollama-local", Some(&conn(Some("http://gpu:11434/v1"))), "clef").unwrap(), "http://gpu:11434/v1/systemone");
        assert_eq!(url("nace", Some(&conn(Some("https://n.example/v1/systemone/"))), "drex").unwrap(), "https://n.example/v1/systemone");
        assert!(url("cloudflare-ai", None, "@cf/cloudflare/clef").is_err());
        assert_eq!(url("cloudflare-ai", Some(&conn(Some("https://api.cloudflare.com/client/v4/accounts/abc/ai/run"))), "@cf/cloudflare/clef").unwrap(), "https://api.cloudflare.com/client/v4/accounts/abc/ai/run/@cf/cloudflare/clef");
        assert!(url("openai", None, "gpt-4o").is_err());
    }

    #[test]
    fn payload_needs_state_and_questions_or_fields() {
        assert!(validate(&json!({"questions": {}})).is_err());
        assert!(validate(&json!({"state": "x"})).is_err());
        assert!(validate(&json!({"state": "x", "questions": {"q": "?"}})).is_ok());
        assert!(validate(&json!({"state": {}, "fields": {"f": "string"}})).is_ok());
        assert_eq!(unwrap(json!({"result": {"answers": {"a": 1}}, "success": true})), json!({"answers": {"a": 1}}));
    }
}
