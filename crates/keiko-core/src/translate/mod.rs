//! Translator format antar-API dengan OpenAI Chat Completions sebagai format poros
//! (hub), seperti open-sse/translator/. Bila format klien sama dengan format
//! upstream, body diteruskan apa adanya (passthrough).

pub mod claude;
pub mod gemini;
pub mod ollama;
pub mod responses;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::sse::SseEvent;
use crate::usage::Usage;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    /// OpenAI Chat Completions.
    Openai,
    /// Anthropic Messages.
    Claude,
    /// Google Gemini generateContent.
    Gemini,
    /// OpenAI Responses API (Codex).
    OpenaiResponses,
    /// Ollama /api/chat.
    Ollama,
    /// Format proprietary yang belum diporting (kiro, cursor, provider web, dll.).
    Unsupported(String),
}

impl Format {
    pub fn from_provider_str(s: &str) -> Format {
        match s {
            "openai" | "" => Format::Openai,
            "claude" | "anthropic" => Format::Claude,
            "gemini" => Format::Gemini,
            "openai-responses" => Format::OpenaiResponses,
            "ollama" => Format::Ollama,
            other => Format::Unsupported(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Format::Openai => "openai",
            Format::Claude => "claude",
            Format::Gemini => "gemini",
            Format::OpenaiResponses => "openai-responses",
            Format::Ollama => "ollama",
            Format::Unsupported(s) => s.as_str(),
        }
    }

    pub fn is_supported_upstream(&self) -> bool {
        !matches!(self, Format::Unsupported(_))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TranslateError {
    #[error("format {0} belum didukung oleh port ini")]
    Unsupported(String),
    #[error("body request tidak valid: {0}")]
    Invalid(String),
}

pub(crate) fn gen_id(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()).or_else(|| b.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Request format apa pun → OpenAI Chat.
pub fn request_to_openai(from: &Format, body: Value) -> Result<Value, TranslateError> {
    match from {
        Format::Openai => Ok(body),
        Format::Claude => Ok(claude::request_to_openai(body)),
        Format::Gemini => Ok(gemini::request_to_openai(body)),
        Format::OpenaiResponses => Ok(responses::request_to_openai(body)),
        Format::Ollama => Ok(ollama::request_to_openai(body)),
        Format::Unsupported(s) => Err(TranslateError::Unsupported(s.clone())),
    }
}

/// OpenAI Chat → request format upstream.
pub fn request_from_openai(to: &Format, body: Value) -> Result<Value, TranslateError> {
    match to {
        Format::Openai | Format::Ollama => Ok(body),
        Format::Claude => Ok(claude::request_from_openai(body)),
        Format::Gemini => Ok(gemini::request_from_openai(body)),
        Format::OpenaiResponses => Ok(responses::request_from_openai(body)),
        Format::Unsupported(s) => Err(TranslateError::Unsupported(s.clone())),
    }
}

/// Terjemahkan request klien ke format upstream. `Ollama` di sisi upstream
/// dilayani lewat endpoint OpenAI-compatible milik Ollama.
pub fn translate_request(from: &Format, to: &Format, body: Value) -> Result<Value, TranslateError> {
    let to_eff = if *to == Format::Ollama { Format::Openai } else { to.clone() };
    if *from == to_eff {
        return Ok(body);
    }
    request_from_openai(&to_eff, request_to_openai(from, body)?)
}

pub fn response_to_openai(from: &Format, body: Value) -> Value {
    match from {
        Format::Claude => claude::response_to_openai(body),
        Format::Gemini => gemini::response_to_openai(body),
        Format::OpenaiResponses => responses::response_to_openai(body),
        _ => body,
    }
}

pub fn response_from_openai(to: &Format, body: Value) -> Value {
    match to {
        Format::Claude => claude::response_from_openai(body),
        Format::Gemini => gemini::response_from_openai(body),
        Format::OpenaiResponses => responses::response_from_openai(body),
        Format::Ollama => ollama::response_from_openai(body),
        _ => body,
    }
}

/// Terjemahkan respons non-stream dari format upstream ke format klien.
pub fn translate_response(upstream: &Format, client: &Format, body: Value) -> Value {
    let up = if *upstream == Format::Ollama { Format::Openai } else { upstream.clone() };
    if up == *client {
        return body;
    }
    response_from_openai(client, response_to_openai(&up, body))
}

/// Ambil pemakaian token dari respons non-stream format apa pun.
pub fn usage_from_response(f: &Format, body: &Value) -> Usage {
    let u = body.get("usage").cloned().unwrap_or(Value::Null);
    match f {
        Format::Openai | Format::Ollama => {
            if body.get("prompt_eval_count").is_some() {
                Usage::from_ollama(body)
            } else {
                Usage::from_openai(&u)
            }
        }
        Format::Claude => Usage::from_claude(&u),
        Format::Gemini => Usage::from_gemini(body.get("usageMetadata").unwrap_or(&Value::Null)),
        Format::OpenaiResponses => Usage::from_responses(&u),
        Format::Unsupported(_) => Usage::default(),
    }
}

/// Satu chunk OpenAI `chat.completion.chunk`.
pub fn openai_chunk(id: &str, model: &str, delta: Value, finish: Option<&str>) -> Value {
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": now_secs(),
        "model": model,
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    })
}

/// Pengurai stream upstream → chunk OpenAI.
pub enum StreamDecoder {
    Openai(OpenaiDecoder),
    Claude(claude::ClaudeDecoder),
    Gemini(gemini::GeminiDecoder),
    Responses(responses::ResponsesDecoder),
}

impl StreamDecoder {
    pub fn new(upstream: &Format, model: &str) -> StreamDecoder {
        match upstream {
            Format::Claude => StreamDecoder::Claude(claude::ClaudeDecoder::new(model)),
            Format::Gemini => StreamDecoder::Gemini(gemini::GeminiDecoder::new(model)),
            Format::OpenaiResponses => StreamDecoder::Responses(responses::ResponsesDecoder::new(model)),
            _ => StreamDecoder::Openai(OpenaiDecoder::default()),
        }
    }

    pub fn on_event(&mut self, ev: &SseEvent) -> Vec<Value> {
        match self {
            StreamDecoder::Openai(d) => d.on_event(ev),
            StreamDecoder::Claude(d) => d.on_event(ev),
            StreamDecoder::Gemini(d) => d.on_event(ev),
            StreamDecoder::Responses(d) => d.on_event(ev),
        }
    }

    pub fn usage(&self) -> Usage {
        match self {
            StreamDecoder::Openai(d) => d.usage,
            StreamDecoder::Claude(d) => d.usage,
            StreamDecoder::Gemini(d) => d.usage,
            StreamDecoder::Responses(d) => d.usage,
        }
    }

    /// true setelah upstream menandai akhir stream.
    pub fn is_done(&self) -> bool {
        match self {
            StreamDecoder::Openai(d) => d.done,
            StreamDecoder::Claude(d) => d.done,
            StreamDecoder::Gemini(_) => false,
            StreamDecoder::Responses(d) => d.done,
        }
    }
}

/// Decoder stream OpenAI: hanya mengurai JSON dan mencatat usage.
#[derive(Debug, Default)]
pub struct OpenaiDecoder {
    pub usage: Usage,
    pub done: bool,
}

impl OpenaiDecoder {
    pub fn on_event(&mut self, ev: &SseEvent) -> Vec<Value> {
        let d = ev.data.trim();
        if d == "[DONE]" {
            self.done = true;
            return vec![];
        }
        match serde_json::from_str::<Value>(d) {
            Ok(v) => {
                if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                    self.usage.merge_max(&Usage::from_openai(u));
                }
                vec![v]
            }
            Err(_) => vec![],
        }
    }
}

/// Penyandi chunk OpenAI → stream format klien (byte siap kirim).
pub enum StreamEncoder {
    Openai,
    Claude(claude::ClaudeEncoder),
    Gemini(gemini::GeminiEncoder),
    Responses(responses::ResponsesEncoder),
    Ollama(ollama::OllamaEncoder),
}

impl StreamEncoder {
    pub fn new(client: &Format, model: &str) -> StreamEncoder {
        match client {
            Format::Claude => StreamEncoder::Claude(claude::ClaudeEncoder::new(model)),
            Format::Gemini => StreamEncoder::Gemini(gemini::GeminiEncoder::new(model)),
            Format::OpenaiResponses => StreamEncoder::Responses(responses::ResponsesEncoder::new(model)),
            Format::Ollama => StreamEncoder::Ollama(ollama::OllamaEncoder::new(model)),
            _ => StreamEncoder::Openai,
        }
    }

    pub fn on_chunk(&mut self, chunk: &Value) -> Vec<u8> {
        match self {
            StreamEncoder::Openai => SseEvent::data(chunk.to_string()).to_bytes(),
            StreamEncoder::Claude(e) => e.on_chunk(chunk),
            StreamEncoder::Gemini(e) => e.on_chunk(chunk),
            StreamEncoder::Responses(e) => e.on_chunk(chunk),
            StreamEncoder::Ollama(e) => e.on_chunk(chunk),
        }
    }

    pub fn finish(&mut self, usage: &Usage) -> Vec<u8> {
        match self {
            StreamEncoder::Openai => SseEvent::data("[DONE]").to_bytes(),
            StreamEncoder::Claude(e) => e.finish(usage),
            StreamEncoder::Gemini(e) => e.finish(usage),
            StreamEncoder::Responses(e) => e.finish(usage),
            StreamEncoder::Ollama(e) => e.finish(usage),
        }
    }
}

/// Rangkai chunk stream OpenAI menjadi satu respons Chat (untuk upstream yang
/// selalu mengalir, seperti Zed).
pub fn chunks_to_response(chunks: &[Value]) -> Value {
    let mut id = String::new();
    let mut model = String::new();
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    let mut finish = "stop".to_string();
    let mut usage = Usage::default();
    for c in chunks {
        if id.is_empty() {
            if let Some(s) = c.get("id").and_then(|v| v.as_str()) {
                id = s.to_string();
            }
        }
        if model.is_empty() {
            if let Some(s) = c.get("model").and_then(|v| v.as_str()) {
                model = s.to_string();
            }
        }
        if let Some(u) = c.get("usage").filter(|u| !u.is_null()) {
            usage.merge_max(&Usage::from_openai(u));
        }
        let Some(ch) = c.pointer("/choices/0") else { continue };
        if let Some(d) = ch.get("delta") {
            if let Some(t) = d.get("content").and_then(|v| v.as_str()) {
                content.push_str(t);
            }
            if let Some(t) = d.get("reasoning_content").and_then(|v| v.as_str()) {
                reasoning.push_str(t);
            }
            if let Some(tcs) = d.get("tool_calls").and_then(|v| v.as_array()) {
                for tc in tcs {
                    let idx = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    while tool_calls.len() <= idx {
                        tool_calls.push(json!({"id": "", "type": "function", "function": {"name": "", "arguments": ""}}));
                    }
                    let slot = &mut tool_calls[idx];
                    if let Some(v) = tc.get("id").and_then(|v| v.as_str()) {
                        slot["id"] = json!(v);
                    }
                    if let Some(n) = tc.pointer("/function/name").and_then(|v| v.as_str()) {
                        let prev = slot["function"]["name"].as_str().unwrap_or("").to_string();
                        slot["function"]["name"] = json!(format!("{prev}{n}"));
                    }
                    if let Some(a) = tc.pointer("/function/arguments").and_then(|v| v.as_str()) {
                        let prev = slot["function"]["arguments"].as_str().unwrap_or("").to_string();
                        slot["function"]["arguments"] = json!(format!("{prev}{a}"));
                    }
                }
            }
        }
        if let Some(f) = ch.get("finish_reason").and_then(|v| v.as_str()) {
            finish = f.to_string();
        }
    }
    let mut msg = json!({"role": "assistant", "content": if content.is_empty() && !tool_calls.is_empty() { Value::Null } else { json!(content) }});
    if !reasoning.is_empty() {
        msg["reasoning_content"] = json!(reasoning);
    }
    if !tool_calls.is_empty() {
        msg["tool_calls"] = json!(tool_calls);
    }
    json!({
        "id": if id.is_empty() { gen_id("chatcmpl-") } else { id },
        "object": "chat.completion",
        "created": now_secs(),
        "model": model,
        "choices": [{"index": 0, "message": msg, "finish_reason": finish}],
        "usage": usage.to_openai(),
    })
}

/// Ubah respons non-stream OpenAI menjadi rangkaian chunk (untuk combo fusion
/// yang menjawab non-stream padahal klien meminta stream).
pub fn response_to_chunks(resp: &Value) -> Vec<Value> {
    let id = resp.get("id").and_then(|v| v.as_str()).unwrap_or("chatcmpl-x").to_string();
    let model = resp.get("model").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let msg = resp.pointer("/choices/0/message").cloned().unwrap_or(json!({}));
    let finish = resp.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()).unwrap_or("stop").to_string();
    let mut out = vec![openai_chunk(&id, &model, json!({"role": "assistant", "content": ""}), None)];
    if let Some(r) = msg.get("reasoning_content").and_then(|v| v.as_str()) {
        out.push(openai_chunk(&id, &model, json!({"reasoning_content": r}), None));
    }
    if let Some(c) = msg.get("content").and_then(|v| v.as_str()) {
        if !c.is_empty() {
            out.push(openai_chunk(&id, &model, json!({"content": c}), None));
        }
    }
    if let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array()) {
        for (i, tc) in tcs.iter().enumerate() {
            let mut t = tc.clone();
            t["index"] = json!(i);
            out.push(openai_chunk(&id, &model, json!({"tool_calls": [t]}), None));
        }
    }
    let mut last = openai_chunk(&id, &model, json!({}), Some(&finish));
    if let Some(u) = resp.get("usage") {
        last["usage"] = u.clone();
    }
    out.push(last);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passthrough_same_format() {
        let b = json!({"model": "x", "messages": []});
        assert_eq!(translate_request(&Format::Openai, &Format::Openai, b.clone()).unwrap(), b);
        assert_eq!(translate_request(&Format::Openai, &Format::Ollama, b.clone()).unwrap(), b);
    }

    #[test]
    fn unsupported_errors() {
        assert!(translate_request(&Format::Openai, &Format::Unsupported("kiro".into()), json!({})).is_err());
    }
}
