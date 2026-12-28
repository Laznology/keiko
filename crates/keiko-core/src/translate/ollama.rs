//! Ollama `/api/chat` di sisi klien (padanan endpoint POST /v1/api/chat 9router).

use serde_json::{json, Value};

use super::text_of;
use crate::usage::Usage;

fn now_rfc3339() -> String {
    let secs = super::now_secs();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if mo <= 2 { 1 } else { 0 };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// Ollama chat request → OpenAI Chat request.
pub fn request_to_openai(body: Value) -> Value {
    let msgs: Vec<Value> = body
        .get("messages")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let role = m.get("role").cloned().unwrap_or(json!("user"));
            let text = text_of(m.get("content").unwrap_or(&Value::Null));
            match m.get("images").and_then(|v| v.as_array()) {
                Some(imgs) if !imgs.is_empty() => {
                    let mut parts = vec![json!({"type": "text", "text": text})];
                    for i in imgs {
                        parts.push(json!({"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{}", i.as_str().unwrap_or(""))}}));
                    }
                    json!({"role": role, "content": parts})
                }
                _ => json!({"role": role, "content": text}),
            }
        })
        .collect();
    let stream = body.get("stream").and_then(|v| v.as_bool()).unwrap_or(true);
    let mut out = json!({"model": body.get("model").cloned().unwrap_or(json!("")), "messages": msgs, "stream": stream});
    if stream {
        out["stream_options"] = json!({"include_usage": true});
    }
    if let Some(o) = body.get("options") {
        for (a, b) in [("temperature", "temperature"), ("top_p", "top_p"), ("num_predict", "max_tokens"), ("stop", "stop")] {
            if let Some(v) = o.get(a) {
                out[b] = v.clone();
            }
        }
    }
    if let Some(t) = body.get("tools") {
        out["tools"] = t.clone();
    }
    out
}

/// OpenAI Chat response → Ollama chat response.
pub fn response_from_openai(body: Value) -> Value {
    let msg = body.pointer("/choices/0/message").cloned().unwrap_or(json!({}));
    let u = Usage::from_openai(body.get("usage").unwrap_or(&Value::Null));
    let mut m = json!({"role": "assistant", "content": text_of(msg.get("content").unwrap_or(&Value::Null))});
    if let Some(tc) = msg.get("tool_calls").and_then(|v| v.as_array()) {
        m["tool_calls"] = json!(tc
            .iter()
            .map(|t| json!({"function": {"name": t.pointer("/function/name"), "arguments": serde_json::from_str::<Value>(t.pointer("/function/arguments").and_then(|v| v.as_str()).unwrap_or("{}")).unwrap_or(json!({}))}}))
            .collect::<Vec<_>>());
    }
    let reason = match body.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()) {
        Some("length") => "length",
        _ => "stop",
    };
    json!({"model": body.get("model").cloned().unwrap_or(json!("")), "created_at": now_rfc3339(), "message": m, "done": true, "done_reason": reason, "prompt_eval_count": u.input_tokens, "eval_count": u.output_tokens})
}

/// Chunk OpenAI → NDJSON Ollama.
#[derive(Debug)]
pub struct OllamaEncoder {
    model: String,
    finish: Option<String>,
}

impl OllamaEncoder {
    pub fn new(model: &str) -> Self {
        OllamaEncoder { model: model.to_string(), finish: None }
    }

    fn line(v: Value) -> Vec<u8> {
        let mut b = v.to_string().into_bytes();
        b.push(b'\n');
        b
    }

    pub fn on_chunk(&mut self, chunk: &Value) -> Vec<u8> {
        if let Some(e) = chunk.get("error") {
            return Self::line(json!({"error": e.to_string()}));
        }
        if let Some(f) = chunk.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()) {
            self.finish = Some(f.to_string());
        }
        match chunk.pointer("/choices/0/delta/content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            Some(t) => Self::line(json!({"model": self.model, "created_at": now_rfc3339(), "message": {"role": "assistant", "content": t}, "done": false})),
            None => vec![],
        }
    }

    pub fn finish(&mut self, usage: &Usage) -> Vec<u8> {
        let reason = if self.finish.as_deref() == Some("length") { "length" } else { "stop" };
        Self::line(json!({"model": self.model, "created_at": now_rfc3339(), "message": {"role": "assistant", "content": ""}, "done": true, "done_reason": reason, "prompt_eval_count": usage.input_tokens, "eval_count": usage.output_tokens}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_format() {
        assert_eq!(now_rfc3339().len(), 20);
    }

    #[test]
    fn request_defaults_to_stream() {
        let r = request_to_openai(json!({"model": "m", "messages": [{"role": "user", "content": "x", "images": ["QQ=="]}], "options": {"num_predict": 5}}));
        assert_eq!(r["stream"], true);
        assert_eq!(r["max_tokens"], 5);
        assert_eq!(r["messages"][0]["content"][1]["type"], "image_url");
    }
}
