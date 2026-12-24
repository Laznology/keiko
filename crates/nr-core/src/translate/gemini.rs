//! OpenAI Chat ↔ Google Gemini generateContent (request, respons, stream).

use serde_json::{json, Value};
use std::collections::HashMap;

use super::{gen_id, openai_chunk, text_of};
use crate::sse::SseEvent;
use crate::usage::Usage;

fn finish_to_openai(s: &str) -> &'static str {
    match s {
        "MAX_TOKENS" => "length",
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" => "content_filter",
        _ => "stop",
    }
}

fn finish_from_openai(s: &str) -> &'static str {
    match s {
        "length" => "MAX_TOKENS",
        "content_filter" => "SAFETY",
        _ => "STOP",
    }
}

/// Buang kata kunci JSON Schema yang ditolak Gemini.
pub fn clean_schema(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut out = serde_json::Map::new();
            for (k, val) in o {
                if matches!(k.as_str(), "$schema" | "additionalProperties" | "strict" | "$id" | "$ref" | "examples" | "default") {
                    continue;
                }
                out.insert(k.clone(), clean_schema(val));
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(clean_schema).collect()),
        other => other.clone(),
    }
}

/// Gemini request → OpenAI Chat request.
pub fn request_to_openai(body: Value) -> Value {
    let mut messages = Vec::new();
    if let Some(si) = body.get("systemInstruction").or_else(|| body.get("system_instruction")) {
        let t = text_of(si.get("parts").unwrap_or(&Value::Null));
        if !t.is_empty() {
            messages.push(json!({"role": "system", "content": t}));
        }
    }
    let mut last_call_ids: HashMap<String, Vec<String>> = HashMap::new();
    for c in body.get("contents").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let role = if c.get("role").and_then(|r| r.as_str()) == Some("model") { "assistant" } else { "user" };
        let mut parts_out = Vec::new();
        let mut tool_calls = Vec::new();
        for p in c.get("parts").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
            if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                if p.get("thought").and_then(|v| v.as_bool()).unwrap_or(false) {
                    continue;
                }
                parts_out.push(json!({"type": "text", "text": t}));
            } else if let Some(d) = p.get("inlineData").or_else(|| p.get("inline_data")) {
                let mime = d.get("mimeType").or_else(|| d.get("mime_type")).and_then(|v| v.as_str()).unwrap_or("image/png");
                parts_out.push(json!({"type": "image_url", "image_url": {"url": format!("data:{mime};base64,{}", d.get("data").and_then(|v| v.as_str()).unwrap_or(""))}}));
            } else if let Some(fc) = p.get("functionCall") {
                let name = fc.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let id = fc.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| gen_id("call_"));
                last_call_ids.entry(name.clone()).or_default().push(id.clone());
                tool_calls.push(json!({"id": id, "type": "function", "function": {"name": name, "arguments": fc.get("args").cloned().unwrap_or(json!({})).to_string()}}));
            } else if let Some(fr) = p.get("functionResponse") {
                let name = fr.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let id = fr.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()).or_else(|| last_call_ids.get_mut(&name).and_then(|v| if v.is_empty() { None } else { Some(v.remove(0)) })).unwrap_or_else(|| gen_id("call_"));
                let resp = fr.get("response").cloned().unwrap_or(Value::Null);
                let content = resp.get("content").map(text_of).unwrap_or_else(|| resp.to_string());
                messages.push(json!({"role": "tool", "tool_call_id": id, "content": content}));
            }
        }
        if role == "assistant" {
            let t: String = parts_out.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect();
            let mut m = json!({"role": "assistant", "content": if t.is_empty() && !tool_calls.is_empty() { Value::Null } else { json!(t) }});
            if !tool_calls.is_empty() {
                m["tool_calls"] = json!(tool_calls);
            }
            messages.push(m);
        } else if !parts_out.is_empty() {
            if parts_out.iter().all(|p| p["type"] == "text") {
                let t: String = parts_out.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect();
                messages.push(json!({"role": "user", "content": t}));
            } else {
                messages.push(json!({"role": "user", "content": parts_out}));
            }
        }
    }
    let mut out = json!({"model": body.get("model").cloned().unwrap_or(json!("")), "messages": messages});
    if let Some(gc) = body.get("generationConfig") {
        for (a, b) in [("temperature", "temperature"), ("topP", "top_p"), ("maxOutputTokens", "max_tokens"), ("stopSequences", "stop")] {
            if let Some(v) = gc.get(a) {
                out[b] = v.clone();
            }
        }
        if let Some(b) = gc.pointer("/thinkingConfig/thinkingBudget").and_then(|v| v.as_i64()) {
            if b > 0 {
                out["reasoning_effort"] = json!(if b <= 2048 { "low" } else if b <= 8192 { "medium" } else { "high" });
            }
        }
    }
    let mut tools = Vec::new();
    for t in body.get("tools").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        for f in t.get("functionDeclarations").or_else(|| t.get("function_declarations")).and_then(|v| v.as_array()).cloned().unwrap_or_default() {
            tools.push(json!({"type": "function", "function": {"name": f.get("name"), "description": f.get("description").cloned().unwrap_or(json!("")), "parameters": f.get("parameters").cloned().unwrap_or(json!({"type": "object"}))}}));
        }
    }
    if !tools.is_empty() {
        out["tools"] = json!(tools);
    }
    out
}

/// OpenAI Chat request → Gemini request (field `model` dihapus; model ada di URL).
pub fn request_from_openai(body: Value) -> Value {
    let mut system = Vec::new();
    let mut contents: Vec<Value> = Vec::new();
    let mut call_names: HashMap<String, String> = HashMap::new();
    let push = |contents: &mut Vec<Value>, role: &str, parts: Vec<Value>| {
        if parts.is_empty() {
            return;
        }
        if let Some(last) = contents.last_mut() {
            if last["role"] == role {
                if let Some(a) = last.get_mut("parts").and_then(|p| p.as_array_mut()) {
                    a.extend(parts);
                    return;
                }
            }
        }
        contents.push(json!({"role": role, "parts": parts}));
    };
    for m in body.get("messages").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user");
        let content = m.get("content").cloned().unwrap_or(Value::Null);
        match role {
            "system" | "developer" => system.push(text_of(&content)),
            "assistant" => {
                let mut parts = Vec::new();
                let t = text_of(&content);
                if !t.is_empty() {
                    parts.push(json!({"text": t}));
                }
                for tc in m.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let name = tc.pointer("/function/name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                        call_names.insert(id.to_string(), name.clone());
                    }
                    let args: Value = serde_json::from_str(tc.pointer("/function/arguments").and_then(|v| v.as_str()).unwrap_or("{}")).unwrap_or(json!({}));
                    parts.push(json!({"functionCall": {"name": name, "args": args}}));
                }
                push(&mut contents, "model", parts);
            }
            "tool" => {
                let id = m.get("tool_call_id").and_then(|v| v.as_str()).unwrap_or("");
                let name = call_names.get(id).cloned().unwrap_or_else(|| "tool".into());
                push(&mut contents, "user", vec![json!({"functionResponse": {"name": name, "response": {"content": text_of(&content)}}})]);
            }
            _ => {
                let parts: Vec<Value> = match &content {
                    Value::Array(ps) => ps
                        .iter()
                        .filter_map(|p| match p.get("type").and_then(|t| t.as_str()) {
                            Some("text") => Some(json!({"text": p.get("text").cloned().unwrap_or(json!(""))})),
                            Some("image_url") => {
                                let url = p.pointer("/image_url/url").and_then(|v| v.as_str()).unwrap_or("");
                                let rest = url.strip_prefix("data:")?;
                                let (meta, data) = rest.split_once(',')?;
                                Some(json!({"inlineData": {"mimeType": meta.trim_end_matches(";base64"), "data": data}}))
                            }
                            _ => None,
                        })
                        .collect(),
                    other => vec![json!({"text": text_of(other)})],
                };
                push(&mut contents, "user", parts);
            }
        }
    }
    let mut out = json!({"contents": contents});
    if !system.is_empty() {
        out["systemInstruction"] = json!({"parts": [{"text": system.join("\n\n")}]});
    }
    let mut gc = serde_json::Map::new();
    for (a, b) in [("temperature", "temperature"), ("top_p", "topP"), ("max_tokens", "maxOutputTokens"), ("max_completion_tokens", "maxOutputTokens")] {
        if let Some(v) = body.get(a) {
            gc.insert(b.to_string(), v.clone());
        }
    }
    if let Some(s) = body.get("stop") {
        gc.insert("stopSequences".into(), if s.is_string() { json!([s]) } else { s.clone() });
    }
    if let Some(e) = body.get("reasoning_effort").and_then(|v| v.as_str()) {
        let b = match e { "low" | "minimal" => 1024, "medium" => 8192, _ => 24576 };
        gc.insert("thinkingConfig".into(), json!({"thinkingBudget": b, "includeThoughts": true}));
    }
    if !gc.is_empty() {
        out["generationConfig"] = Value::Object(gc);
    }
    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let decl: Vec<Value> = tools
            .iter()
            .filter_map(|t| t.get("function"))
            .map(|f| json!({"name": f.get("name"), "description": f.get("description").cloned().unwrap_or(json!("")), "parameters": clean_schema(f.get("parameters").unwrap_or(&json!({"type": "object"})))}))
            .collect();
        if !decl.is_empty() {
            out["tools"] = json!([{"functionDeclarations": decl}]);
        }
    }
    out
}

fn parts_to_openai(parts: &[Value]) -> (String, String, Vec<Value>) {
    let mut text = String::new();
    let mut thought = String::new();
    let mut calls = Vec::new();
    for p in parts {
        if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
            if p.get("thought").and_then(|v| v.as_bool()).unwrap_or(false) {
                thought.push_str(t);
            } else {
                text.push_str(t);
            }
        } else if let Some(fc) = p.get("functionCall") {
            calls.push(json!({"id": fc.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| gen_id("call_")), "type": "function", "function": {"name": fc.get("name"), "arguments": fc.get("args").cloned().unwrap_or(json!({})).to_string()}}));
        }
    }
    (text, thought, calls)
}

/// Respons Gemini → respons OpenAI Chat.
pub fn response_to_openai(body: Value) -> Value {
    let cand = body.pointer("/candidates/0").cloned().unwrap_or(json!({}));
    let parts = cand.pointer("/content/parts").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let (text, thought, calls) = parts_to_openai(&parts);
    let mut msg = json!({"role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { json!(text) }});
    if !thought.is_empty() {
        msg["reasoning_content"] = json!(thought);
    }
    let finish = if !calls.is_empty() { "tool_calls" } else { finish_to_openai(cand.get("finishReason").and_then(|v| v.as_str()).unwrap_or("STOP")) };
    if !calls.is_empty() {
        msg["tool_calls"] = json!(calls);
    }
    json!({
        "id": body.get("responseId").cloned().unwrap_or(json!(gen_id("chatcmpl-"))),
        "object": "chat.completion",
        "created": super::now_secs(),
        "model": body.get("modelVersion").cloned().unwrap_or(json!("")),
        "choices": [{"index": 0, "message": msg, "finish_reason": finish}],
        "usage": Usage::from_gemini(body.get("usageMetadata").unwrap_or(&Value::Null)).to_openai(),
    })
}

/// Respons OpenAI Chat → respons Gemini.
pub fn response_from_openai(body: Value) -> Value {
    let msg = body.pointer("/choices/0/message").cloned().unwrap_or(json!({}));
    let mut parts = Vec::new();
    if let Some(r) = msg.get("reasoning_content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        parts.push(json!({"text": r, "thought": true}));
    }
    let t = text_of(msg.get("content").unwrap_or(&Value::Null));
    if !t.is_empty() {
        parts.push(json!({"text": t}));
    }
    for tc in msg.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let args: Value = serde_json::from_str(tc.pointer("/function/arguments").and_then(|v| v.as_str()).unwrap_or("{}")).unwrap_or(json!({}));
        parts.push(json!({"functionCall": {"name": tc.pointer("/function/name"), "args": args}}));
    }
    let usage = Usage::from_openai(body.get("usage").unwrap_or(&Value::Null));
    json!({
        "candidates": [{"content": {"role": "model", "parts": parts}, "finishReason": finish_from_openai(body.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()).unwrap_or("stop")), "index": 0}],
        "usageMetadata": usage.to_gemini(),
        "modelVersion": body.get("model").cloned().unwrap_or(json!("")),
    })
}

/// Stream Gemini (`alt=sse`) → chunk OpenAI.
#[derive(Debug)]
pub struct GeminiDecoder {
    id: String,
    model: String,
    started: bool,
    next_tool: i64,
    saw_tool: bool,
    pub usage: Usage,
}

impl GeminiDecoder {
    pub fn new(model: &str) -> Self {
        GeminiDecoder { id: gen_id("chatcmpl-"), model: model.to_string(), started: false, next_tool: 0, saw_tool: false, usage: Usage::default() }
    }

    pub fn on_event(&mut self, ev: &SseEvent) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else { return vec![] };
        let mut out = Vec::new();
        if v.get("error").is_some() {
            return vec![json!({"error": v["error"].clone()})];
        }
        if !self.started {
            self.started = true;
            out.push(openai_chunk(&self.id, &self.model, json!({"role": "assistant", "content": ""}), None));
        }
        if let Some(u) = v.get("usageMetadata") {
            self.usage.merge_max(&Usage::from_gemini(u));
        }
        let cand = v.pointer("/candidates/0").cloned().unwrap_or(json!({}));
        let parts = cand.pointer("/content/parts").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let (text, thought, calls) = parts_to_openai(&parts);
        if !thought.is_empty() {
            out.push(openai_chunk(&self.id, &self.model, json!({"reasoning_content": thought}), None));
        }
        if !text.is_empty() {
            out.push(openai_chunk(&self.id, &self.model, json!({"content": text}), None));
        }
        for mut c in calls {
            self.saw_tool = true;
            c["index"] = json!(self.next_tool);
            self.next_tool += 1;
            out.push(openai_chunk(&self.id, &self.model, json!({"tool_calls": [c]}), None));
        }
        if let Some(f) = cand.get("finishReason").and_then(|v| v.as_str()) {
            let fr = if self.saw_tool { "tool_calls" } else { finish_to_openai(f) };
            let mut c = openai_chunk(&self.id, &self.model, json!({}), Some(fr));
            c["usage"] = self.usage.to_openai();
            out.push(c);
        }
        out
    }
}

/// Chunk OpenAI → stream Gemini.
#[derive(Debug)]
pub struct GeminiEncoder {
    model: String,
    tools: HashMap<i64, (String, String)>,
    finish: Option<String>,
}

impl GeminiEncoder {
    pub fn new(model: &str) -> Self {
        GeminiEncoder { model: model.to_string(), tools: HashMap::new(), finish: None }
    }

    fn frame(&self, parts: Vec<Value>, finish: Option<&str>, usage: Option<&Usage>) -> Vec<u8> {
        let mut c = json!({"content": {"role": "model", "parts": parts}, "index": 0});
        if let Some(f) = finish {
            c["finishReason"] = json!(f);
        }
        let mut v = json!({"candidates": [c], "modelVersion": self.model});
        if let Some(u) = usage {
            v["usageMetadata"] = u.to_gemini();
        }
        SseEvent::data(v.to_string()).to_bytes()
    }

    pub fn on_chunk(&mut self, chunk: &Value) -> Vec<u8> {
        if let Some(err) = chunk.get("error") {
            return SseEvent::data(json!({"error": err}).to_string()).to_bytes();
        }
        let Some(choice) = chunk.pointer("/choices/0") else { return vec![] };
        let d = choice.get("delta").cloned().unwrap_or(json!({}));
        let mut parts = Vec::new();
        if let Some(r) = d.get("reasoning_content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            parts.push(json!({"text": r, "thought": true}));
        }
        if let Some(t) = d.get("content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            parts.push(json!({"text": t}));
        }
        for tc in d.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
            let i = tc.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
            let e = self.tools.entry(i).or_insert((String::new(), String::new()));
            if let Some(n) = tc.pointer("/function/name").and_then(|v| v.as_str()) {
                e.0.push_str(n);
            }
            if let Some(a) = tc.pointer("/function/arguments").and_then(|v| v.as_str()) {
                e.1.push_str(a);
            }
        }
        if let Some(f) = choice.get("finish_reason").and_then(|v| v.as_str()) {
            self.finish = Some(f.to_string());
        }
        if parts.is_empty() { vec![] } else { self.frame(parts, None, None) }
    }

    pub fn finish(&mut self, usage: &Usage) -> Vec<u8> {
        let mut keys: Vec<i64> = self.tools.keys().copied().collect();
        keys.sort();
        let parts: Vec<Value> = keys
            .iter()
            .map(|k| {
                let (n, a) = &self.tools[k];
                json!({"functionCall": {"name": n, "args": serde_json::from_str::<Value>(a).unwrap_or(json!({}))}})
            })
            .collect();
        let f = finish_from_openai(self.finish.as_deref().unwrap_or("stop"));
        self.frame(parts, Some(f), Some(usage))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::SseParser;

    #[test]
    fn request_roundtrip() {
        let oa = json!({"model": "gemini-2.5-pro", "messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": null, "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "f", "arguments": "{\"x\":1}"}}]},
            {"role": "tool", "tool_call_id": "c1", "content": "res"}
        ], "max_tokens": 50, "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object", "additionalProperties": false}}}]});
        let g = request_from_openai(oa);
        assert_eq!(g["systemInstruction"]["parts"][0]["text"], "sys");
        assert_eq!(g["contents"][1]["parts"][0]["functionCall"]["args"]["x"], 1);
        assert_eq!(g["contents"][2]["parts"][0]["functionResponse"]["name"], "f");
        assert_eq!(g["generationConfig"]["maxOutputTokens"], 50);
        assert!(g["tools"][0]["functionDeclarations"][0]["parameters"].get("additionalProperties").is_none());
        let back = request_to_openai(g);
        assert_eq!(back["messages"][3]["role"], "tool");
        assert_eq!(back["messages"][2]["tool_calls"][0]["function"]["name"], "f");
    }

    #[test]
    fn stream_decoder() {
        let raw = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hi\"}]}}]}\n\ndata: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":4,\"candidatesTokenCount\":2}}\n\n";
        let mut p = SseParser::default();
        let mut d = GeminiDecoder::new("g");
        let chunks: Vec<Value> = p.feed(raw.as_bytes()).iter().flat_map(|e| d.on_event(e)).collect();
        let text: String = chunks.iter().filter_map(|c| c.pointer("/choices/0/delta/content").and_then(|v| v.as_str())).collect();
        assert_eq!(text, "Hi!");
        assert_eq!(d.usage.input_tokens, 4);
        let mut e = GeminiEncoder::new("g");
        let mut out = Vec::new();
        for c in &chunks {
            out.extend(e.on_chunk(c));
        }
        out.extend(e.finish(&d.usage));
        let evs = SseParser::default().feed(&out);
        let last: Value = serde_json::from_str(&evs.last().unwrap().data).unwrap();
        assert_eq!(last["usageMetadata"]["promptTokenCount"], 4);
    }
}
