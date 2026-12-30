//! OpenAI Chat ↔ Anthropic Messages (request, respons, stream).

use serde_json::{json, Value};
use std::collections::HashMap;

use super::{gen_id, openai_chunk, text_of};
use crate::sse::SseEvent;
use crate::usage::Usage;

pub const DEFAULT_MAX_TOKENS: i64 = 8192;

fn stop_to_openai(s: &str) -> &'static str {
    match s {
        "max_tokens" => "length",
        "tool_use" => "tool_calls",
        "refusal" => "content_filter",
        _ => "stop",
    }
}

fn stop_from_openai(s: &str) -> &'static str {
    match s {
        "length" => "max_tokens",
        "tool_calls" | "function_call" => "tool_use",
        _ => "end_turn",
    }
}

fn image_block_to_openai(b: &Value) -> Value {
    let src = b.get("source").cloned().unwrap_or(json!({}));
    let url = match src.get("type").and_then(|t| t.as_str()) {
        Some("base64") => format!(
            "data:{};base64,{}",
            src.get("media_type").and_then(|v| v.as_str()).unwrap_or("image/png"),
            src.get("data").and_then(|v| v.as_str()).unwrap_or("")
        ),
        _ => src.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
    };
    json!({"type": "image_url", "image_url": {"url": url}})
}

fn image_url_to_claude(part: &Value) -> Value {
    let url = part.pointer("/image_url/url").and_then(|v| v.as_str()).or_else(|| part.get("image_url").and_then(|v| v.as_str())).unwrap_or("");
    if let Some(rest) = url.strip_prefix("data:") {
        if let Some((meta, data)) = rest.split_once(',') {
            let media = meta.trim_end_matches(";base64");
            return json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": data}});
        }
    }
    json!({"type": "image", "source": {"type": "url", "url": url}})
}

/// Anthropic Messages request → OpenAI Chat request.
pub fn request_to_openai(body: Value) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(sys) = body.get("system") {
        let t = text_of(sys);
        if !t.is_empty() {
            messages.push(json!({"role": "system", "content": t}));
        }
    }
    for m in body.get("messages").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user").to_string();
        let content = m.get("content").cloned().unwrap_or(Value::Null);
        let Some(blocks) = content.as_array() else {
            messages.push(json!({"role": role, "content": text_of(&content)}));
            continue;
        };
        let mut parts: Vec<Value> = Vec::new();
        let mut tool_calls: Vec<Value> = Vec::new();
        let mut reasoning = String::new();
        let mut tool_results: Vec<Value> = Vec::new();
        for b in blocks {
            match b.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "text" => parts.push(json!({"type": "text", "text": b.get("text").cloned().unwrap_or(json!(""))})),
                "image" => parts.push(image_block_to_openai(b)),
                "thinking" => reasoning.push_str(b.get("thinking").and_then(|v| v.as_str()).unwrap_or("")),
                "tool_use" => tool_calls.push(json!({
                    "id": b.get("id").cloned().unwrap_or(json!(gen_id("toolu_"))),
                    "type": "function",
                    "function": {
                        "name": b.get("name").cloned().unwrap_or(json!("")),
                        "arguments": b.get("input").map(|i| i.to_string()).unwrap_or_else(|| "{}".into()),
                    }
                })),
                "tool_result" => {
                    let c = b.get("content").cloned().unwrap_or(Value::Null);
                    let mut text = text_of(&c);
                    if b.get("is_error").and_then(|v| v.as_bool()).unwrap_or(false) {
                        text = format!("[error] {text}");
                    }
                    tool_results.push(json!({"role": "tool", "tool_call_id": b.get("tool_use_id").cloned().unwrap_or(json!("")), "content": text}));
                }
                _ => {}
            }
        }
        messages.extend(tool_results);
        if role == "assistant" {
            let text: String = parts.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("");
            let mut msg = json!({"role": "assistant", "content": if text.is_empty() && !tool_calls.is_empty() { Value::Null } else { json!(text) }});
            if !tool_calls.is_empty() {
                msg["tool_calls"] = json!(tool_calls);
            }
            if !reasoning.is_empty() {
                msg["reasoning_content"] = json!(reasoning);
            }
            messages.push(msg);
        } else if !parts.is_empty() {
            let only_text = parts.iter().all(|p| p.get("type").and_then(|t| t.as_str()) == Some("text"));
            if only_text {
                let t: String = parts.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("");
                messages.push(json!({"role": role, "content": t}));
            } else {
                messages.push(json!({"role": role, "content": parts}));
            }
        }
    }
    let mut out = json!({"model": body.get("model").cloned().unwrap_or(json!("")), "messages": messages});
    for (k_in, k_out) in [("max_tokens", "max_tokens"), ("temperature", "temperature"), ("top_p", "top_p"), ("stream", "stream")] {
        if let Some(v) = body.get(k_in) {
            out[k_out] = v.clone();
        }
    }
    if let Some(s) = body.get("stop_sequences") {
        out["stop"] = s.clone();
    }
    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let t: Vec<Value> = tools
            .iter()
            .filter(|t| t.get("input_schema").is_some() || t.get("type").is_none())
            .map(|t| json!({"type": "function", "function": {
                "name": t.get("name").cloned().unwrap_or(json!("")),
                "description": t.get("description").cloned().unwrap_or(json!("")),
                "parameters": t.get("input_schema").cloned().unwrap_or(json!({"type": "object"})),
            }}))
            .collect();
        if !t.is_empty() {
            out["tools"] = json!(t);
        }
    }
    if let Some(tc) = body.get("tool_choice") {
        out["tool_choice"] = match tc.get("type").and_then(|v| v.as_str()) {
            Some("any") => json!("required"),
            Some("none") => json!("none"),
            Some("tool") => json!({"type": "function", "function": {"name": tc.get("name").cloned().unwrap_or(json!(""))}}),
            _ => json!("auto"),
        };
    }
    if let Some(th) = body.get("thinking") {
        if th.get("type").and_then(|v| v.as_str()) == Some("enabled") {
            let b = th.get("budget_tokens").and_then(|v| v.as_i64()).unwrap_or(4096);
            out["reasoning_effort"] = json!(if b <= 2048 { "low" } else if b <= 8192 { "medium" } else { "high" });
        }
    }
    if out.get("stream").and_then(|v| v.as_bool()).unwrap_or(false) {
        out["stream_options"] = json!({"include_usage": true});
    }
    if let Some(u) = body.pointer("/metadata/user_id") {
        out["user"] = u.clone();
    }
    out
}

fn push_merge(msgs: &mut Vec<Value>, role: &str, mut blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = msgs.last_mut() {
        if last.get("role").and_then(|r| r.as_str()) == Some(role) {
            if let Some(arr) = last.get_mut("content").and_then(|c| c.as_array_mut()) {
                arr.append(&mut blocks);
                return;
            }
        }
    }
    msgs.push(json!({"role": role, "content": blocks}));
}

/// OpenAI Chat request → Anthropic Messages request.
pub fn request_from_openai(body: Value) -> Value {
    let mut system: Vec<String> = Vec::new();
    let mut msgs: Vec<Value> = Vec::new();
    for m in body.get("messages").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user");
        let content = m.get("content").cloned().unwrap_or(Value::Null);
        match role {
            "system" | "developer" => system.push(text_of(&content)),
            "tool" => push_merge(
                &mut msgs,
                "user",
                vec![json!({"type": "tool_result", "tool_use_id": m.get("tool_call_id").cloned().unwrap_or(json!("")), "content": text_of(&content), "is_error": false})],
            ),
            "assistant" => {
                let mut blocks = Vec::new();
                let t = text_of(&content);
                if !t.is_empty() {
                    blocks.push(json!({"type": "text", "text": t}));
                }
                for tc in m.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let args = tc.pointer("/function/arguments").and_then(|v| v.as_str()).unwrap_or("{}");
                    let input: Value = serde_json::from_str(args).unwrap_or(json!({}));
                    blocks.push(json!({"type": "tool_use", "id": tc.get("id").cloned().unwrap_or(json!(gen_id("toolu_"))), "name": tc.pointer("/function/name").cloned().unwrap_or(json!("")), "input": input}));
                }
                push_merge(&mut msgs, "assistant", blocks);
            }
            _ => {
                let blocks: Vec<Value> = match &content {
                    Value::Array(parts) => parts
                        .iter()
                        .filter_map(|p| match p.get("type").and_then(|t| t.as_str()) {
                            Some("text") => Some(json!({"type": "text", "text": p.get("text").cloned().unwrap_or(json!(""))})),
                            Some("image_url") => Some(image_url_to_claude(p)),
                            _ => None,
                        })
                        .collect(),
                    other => {
                        let t = text_of(other);
                        if t.is_empty() { vec![] } else { vec![json!({"type": "text", "text": t})] }
                    }
                };
                push_merge(&mut msgs, "user", blocks);
            }
        }
    }
    let max = body.get("max_tokens").or_else(|| body.get("max_completion_tokens")).and_then(|v| v.as_i64()).unwrap_or(DEFAULT_MAX_TOKENS);
    let mut out = json!({"model": body.get("model").cloned().unwrap_or(json!("")), "messages": msgs, "max_tokens": max});
    if !system.is_empty() {
        out["system"] = json!(system.join("\n\n"));
    }
    for k in ["temperature", "top_p", "stream"] {
        if let Some(v) = body.get(k) {
            out[k] = v.clone();
        }
    }
    if let Some(stop) = body.get("stop") {
        out["stop_sequences"] = if stop.is_string() { json!([stop]) } else { stop.clone() };
    }
    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let t: Vec<Value> = tools
            .iter()
            .filter_map(|t| t.get("function"))
            .map(|f| json!({"name": f.get("name").cloned().unwrap_or(json!("")), "description": f.get("description").cloned().unwrap_or(json!("")), "input_schema": f.get("parameters").cloned().unwrap_or(json!({"type": "object", "properties": {}}))}))
            .collect();
        if !t.is_empty() {
            out["tools"] = json!(t);
        }
    }
    if let Some(tc) = body.get("tool_choice") {
        let v = match tc {
            Value::String(s) if s == "required" => Some(json!({"type": "any"})),
            Value::String(s) if s == "none" => Some(json!({"type": "none"})),
            Value::String(_) => Some(json!({"type": "auto"})),
            Value::Object(_) => tc.pointer("/function/name").map(|n| json!({"type": "tool", "name": n})),
            _ => None,
        };
        if let Some(v) = v {
            out["tool_choice"] = v;
        }
    }
    if let Some(e) = body.get("reasoning_effort").and_then(|v| v.as_str()) {
        let budget = match e { "low" | "minimal" => 1024, "medium" => 4096, _ => 16384 };
        if budget < max {
            out["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
        }
    }
    if let Some(u) = body.get("user") {
        out["metadata"] = json!({"user_id": u});
    }
    out
}

/// Respons Anthropic → respons OpenAI Chat.
pub fn response_to_openai(body: Value) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    for b in body.get("content").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        match b.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "text" => text.push_str(b.get("text").and_then(|v| v.as_str()).unwrap_or("")),
            "thinking" => reasoning.push_str(b.get("thinking").and_then(|v| v.as_str()).unwrap_or("")),
            "tool_use" => tool_calls.push(json!({"id": b.get("id"), "type": "function", "function": {"name": b.get("name"), "arguments": b.get("input").map(|i| i.to_string()).unwrap_or_else(|| "{}".into())}})),
            _ => {}
        }
    }
    let mut msg = json!({"role": "assistant", "content": if text.is_empty() && !tool_calls.is_empty() { Value::Null } else { json!(text) }});
    if !tool_calls.is_empty() {
        msg["tool_calls"] = json!(tool_calls);
    }
    if !reasoning.is_empty() {
        msg["reasoning_content"] = json!(reasoning);
    }
    let usage = Usage::from_claude(body.get("usage").unwrap_or(&Value::Null));
    json!({
        "id": body.get("id").cloned().unwrap_or(json!(gen_id("chatcmpl-"))),
        "object": "chat.completion",
        "created": super::now_secs(),
        "model": body.get("model").cloned().unwrap_or(json!("")),
        "choices": [{"index": 0, "message": msg, "finish_reason": stop_to_openai(body.get("stop_reason").and_then(|v| v.as_str()).unwrap_or("end_turn"))}],
        "usage": usage.to_openai(),
    })
}

/// Respons OpenAI Chat → respons Anthropic.
pub fn response_from_openai(body: Value) -> Value {
    let msg = body.pointer("/choices/0/message").cloned().unwrap_or(json!({}));
    let mut content = Vec::new();
    if let Some(r) = msg.get("reasoning_content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        content.push(json!({"type": "thinking", "thinking": r, "signature": ""}));
    }
    let t = text_of(msg.get("content").unwrap_or(&Value::Null));
    if !t.is_empty() {
        content.push(json!({"type": "text", "text": t}));
    }
    for tc in msg.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let input: Value = serde_json::from_str(tc.pointer("/function/arguments").and_then(|v| v.as_str()).unwrap_or("{}")).unwrap_or(json!({}));
        content.push(json!({"type": "tool_use", "id": tc.get("id"), "name": tc.pointer("/function/name"), "input": input}));
    }
    let usage = Usage::from_openai(body.get("usage").unwrap_or(&Value::Null));
    json!({
        "id": body.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| gen_id("msg_")),
        "type": "message",
        "role": "assistant",
        "model": body.get("model").cloned().unwrap_or(json!("")),
        "content": content,
        "stop_reason": stop_from_openai(body.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()).unwrap_or("stop")),
        "stop_sequence": Value::Null,
        "usage": usage.to_claude(),
    })
}

/// Stream Anthropic → chunk OpenAI.
#[derive(Debug)]
pub struct ClaudeDecoder {
    id: String,
    model: String,
    tool_index: HashMap<i64, i64>,
    next_tool: i64,
    pub usage: Usage,
    pub done: bool,
}

impl ClaudeDecoder {
    pub fn new(model: &str) -> Self {
        ClaudeDecoder { id: gen_id("chatcmpl-"), model: model.to_string(), tool_index: HashMap::new(), next_tool: 0, usage: Usage::default(), done: false }
    }

    pub fn on_event(&mut self, ev: &SseEvent) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else { return vec![] };
        let ty = v.get("type").and_then(|t| t.as_str()).or(ev.event.as_deref()).unwrap_or("").to_string();
        let mut out = Vec::new();
        match ty.as_str() {
            "message_start" => {
                if let Some(id) = v.pointer("/message/id").and_then(|x| x.as_str()) {
                    self.id = id.to_string();
                }
                if let Some(m) = v.pointer("/message/model").and_then(|x| x.as_str()) {
                    self.model = m.to_string();
                }
                if let Some(u) = v.pointer("/message/usage") {
                    self.usage.merge_max(&Usage::from_claude(u));
                }
                out.push(openai_chunk(&self.id, &self.model, json!({"role": "assistant", "content": ""}), None));
            }
            "content_block_start" => {
                let idx = v.get("index").and_then(|x| x.as_i64()).unwrap_or(0);
                let block = v.get("content_block").cloned().unwrap_or(json!({}));
                if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                    let ti = self.next_tool;
                    self.next_tool += 1;
                    self.tool_index.insert(idx, ti);
                    out.push(openai_chunk(&self.id, &self.model, json!({"tool_calls": [{"index": ti, "id": block.get("id"), "type": "function", "function": {"name": block.get("name"), "arguments": ""}}]}), None));
                }
            }
            "content_block_delta" => {
                let idx = v.get("index").and_then(|x| x.as_i64()).unwrap_or(0);
                let d = v.get("delta").cloned().unwrap_or(json!({}));
                match d.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "text_delta" => out.push(openai_chunk(&self.id, &self.model, json!({"content": d.get("text")}), None)),
                    "thinking_delta" => out.push(openai_chunk(&self.id, &self.model, json!({"reasoning_content": d.get("thinking")}), None)),
                    "input_json_delta" => {
                        let ti = self.tool_index.get(&idx).copied().unwrap_or(0);
                        out.push(openai_chunk(&self.id, &self.model, json!({"tool_calls": [{"index": ti, "function": {"arguments": d.get("partial_json")}}]}), None));
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(u) = v.get("usage") {
                    let mut nu = Usage::from_claude(u);
                    if nu.input_tokens == 0 {
                        nu.input_tokens = self.usage.input_tokens;
                        nu.cache_read_tokens = self.usage.cache_read_tokens;
                        nu.cache_write_tokens = self.usage.cache_write_tokens;
                    }
                    self.usage.merge_max(&nu);
                }
                if let Some(sr) = v.pointer("/delta/stop_reason").and_then(|x| x.as_str()) {
                    out.push(openai_chunk(&self.id, &self.model, json!({}), Some(stop_to_openai(sr))));
                }
            }
            "message_stop" => {
                self.done = true;
                let mut c = json!({"id": self.id, "object": "chat.completion.chunk", "created": super::now_secs(), "model": self.model, "choices": []});
                c["usage"] = self.usage.to_openai();
                out.push(c);
            }
            "error" => {
                self.done = true;
                out.push(json!({"error": v.get("error").cloned().unwrap_or(v.clone())}));
            }
            _ => {}
        }
        out
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Open {
    Text,
    Thinking,
    Tool(i64),
}

/// Chunk OpenAI → stream Anthropic.
#[derive(Debug)]
pub struct ClaudeEncoder {
    id: String,
    model: String,
    started: bool,
    next_block: i64,
    open: Option<(Open, i64)>,
    tool_blocks: HashMap<i64, i64>,
    finish: Option<String>,
}

impl ClaudeEncoder {
    pub fn new(model: &str) -> Self {
        ClaudeEncoder { id: gen_id("msg_"), model: model.to_string(), started: false, next_block: 0, open: None, tool_blocks: HashMap::new(), finish: None }
    }

    fn ev(name: &str, data: Value) -> Vec<u8> {
        SseEvent::named(name, data.to_string()).to_bytes()
    }

    fn start(&mut self, out: &mut Vec<u8>) {
        if self.started {
            return;
        }
        self.started = true;
        out.extend(Self::ev("message_start", json!({"type": "message_start", "message": {"id": self.id, "type": "message", "role": "assistant", "model": self.model, "content": [], "stop_reason": null, "stop_sequence": null, "usage": {"input_tokens": 0, "output_tokens": 0}}})));
    }

    fn close(&mut self, out: &mut Vec<u8>) {
        if let Some((_, idx)) = self.open.take() {
            out.extend(Self::ev("content_block_stop", json!({"type": "content_block_stop", "index": idx})));
        }
    }

    fn ensure(&mut self, kind: Open, block: Value, out: &mut Vec<u8>) -> i64 {
        if let Some((k, idx)) = self.open {
            if k == kind {
                return idx;
            }
        }
        self.close(out);
        let idx = self.next_block;
        self.next_block += 1;
        self.open = Some((kind, idx));
        out.extend(Self::ev("content_block_start", json!({"type": "content_block_start", "index": idx, "content_block": block})));
        idx
    }

    pub fn on_chunk(&mut self, chunk: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(err) = chunk.get("error") {
            out.extend(Self::ev("error", json!({"type": "error", "error": err})));
            return out;
        }
        self.start(&mut out);
        let Some(choice) = chunk.pointer("/choices/0") else { return out };
        let d = choice.get("delta").cloned().unwrap_or(json!({}));
        if let Some(r) = d.get("reasoning_content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            let idx = self.ensure(Open::Thinking, json!({"type": "thinking", "thinking": ""}), &mut out);
            out.extend(Self::ev("content_block_delta", json!({"type": "content_block_delta", "index": idx, "delta": {"type": "thinking_delta", "thinking": r}})));
        }
        if let Some(t) = d.get("content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            let idx = self.ensure(Open::Text, json!({"type": "text", "text": ""}), &mut out);
            out.extend(Self::ev("content_block_delta", json!({"type": "content_block_delta", "index": idx, "delta": {"type": "text_delta", "text": t}})));
        }
        for tc in d.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
            let ti = tc.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
            let idx = if !self.tool_blocks.contains_key(&ti) || tc.get("id").and_then(|v| v.as_str()).is_some() && self.open.map(|o| o.0) != Some(Open::Tool(ti)) {
                let id = tc.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| gen_id("toolu_"));
                let idx = self.ensure(Open::Tool(ti), json!({"type": "tool_use", "id": id, "name": tc.pointer("/function/name").cloned().unwrap_or(json!("")), "input": {}}), &mut out);
                self.tool_blocks.insert(ti, idx);
                idx
            } else {
                self.tool_blocks[&ti]
            };
            if let Some(a) = tc.pointer("/function/arguments").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                out.extend(Self::ev("content_block_delta", json!({"type": "content_block_delta", "index": idx, "delta": {"type": "input_json_delta", "partial_json": a}})));
            }
        }
        if let Some(f) = choice.get("finish_reason").and_then(|v| v.as_str()) {
            self.finish = Some(f.to_string());
        }
        out
    }

    pub fn finish(&mut self, usage: &Usage) -> Vec<u8> {
        let mut out = Vec::new();
        self.start(&mut out);
        self.close(&mut out);
        let stop = stop_from_openai(self.finish.as_deref().unwrap_or("stop"));
        out.extend(Self::ev("message_delta", json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null}, "usage": usage.to_claude()})));
        out.extend(Self::ev("message_stop", json!({"type": "message_stop"})));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::SseParser;

    #[test]
    fn request_roundtrip_with_tools() {
        let claude = json!({
            "model": "claude-x", "max_tokens": 100, "system": [{"type": "text", "text": "be nice"}],
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": [{"type": "text", "text": "calling"}, {"type": "tool_use", "id": "t1", "name": "ls", "input": {"p": "/"}}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "a b"}]}
            ],
            "tools": [{"name": "ls", "description": "list", "input_schema": {"type": "object"}}],
            "tool_choice": {"type": "any"}
        });
        let oa = request_to_openai(claude);
        assert_eq!(oa["messages"][0]["role"], "system");
        assert_eq!(oa["messages"][2]["tool_calls"][0]["function"]["name"], "ls");
        assert_eq!(oa["messages"][3]["role"], "tool");
        assert_eq!(oa["tool_choice"], "required");
        let back = request_from_openai(oa);
        assert_eq!(back["system"], "be nice");
        assert_eq!(back["messages"][1]["content"][1]["type"], "tool_use");
        assert_eq!(back["messages"][1]["content"][1]["input"]["p"], "/");
        assert_eq!(back["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(back["tool_choice"]["type"], "any");
    }

    #[test]
    fn image_data_url() {
        let oa = json!({"model": "m", "messages": [{"role": "user", "content": [{"type": "text", "text": "x"}, {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,AAA"}}]}]});
        let c = request_from_openai(oa);
        assert_eq!(c["messages"][0]["content"][1]["source"]["media_type"], "image/jpeg");
        assert_eq!(c["messages"][0]["content"][1]["source"]["data"], "AAA");
    }

    #[test]
    fn response_usage_and_stop() {
        let r = response_to_openai(json!({"id": "msg_1", "model": "c", "content": [{"type": "text", "text": "ok"}], "stop_reason": "max_tokens", "usage": {"input_tokens": 3, "output_tokens": 2, "cache_read_input_tokens": 10}}));
        assert_eq!(r["choices"][0]["finish_reason"], "length");
        assert_eq!(r["usage"]["prompt_tokens"], 13);
        assert_eq!(r["usage"]["prompt_tokens_details"]["cached_tokens"], 10);
        let back = response_from_openai(r);
        assert_eq!(back["usage"]["input_tokens"], 3);
        assert_eq!(back["stop_reason"], "max_tokens");
    }

    #[test]
    fn stream_decode_then_encode() {
        let raw = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_9\",\"model\":\"c\",\"usage\":{\"input_tokens\":5,\"cache_read_input_tokens\":7,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hal\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"o\"}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu\",\"name\":\"ls\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"a\\\":1}\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
        );
        let mut p = SseParser::default();
        let mut d = ClaudeDecoder::new("c");
        let chunks: Vec<Value> = p.feed(raw.as_bytes()).iter().flat_map(|e| d.on_event(e)).collect();
        let text: String = chunks.iter().filter_map(|c| c.pointer("/choices/0/delta/content").and_then(|v| v.as_str())).collect();
        assert_eq!(text, "Halo");
        assert!(chunks.iter().any(|c| c.pointer("/choices/0/finish_reason") == Some(&json!("tool_calls"))));
        assert_eq!(d.usage.input_tokens, 12);
        assert_eq!(d.usage.cache_read_tokens, 7);
        assert_eq!(d.usage.output_tokens, 9);
        assert!(d.done);

        let mut e = ClaudeEncoder::new("c");
        let mut bytes = Vec::new();
        for c in &chunks {
            bytes.extend(e.on_chunk(c));
        }
        bytes.extend(e.finish(&d.usage));
        let mut p2 = SseParser::default();
        let evs = p2.feed(&bytes);
        let names: Vec<String> = evs.iter().map(|e| e.event.clone().unwrap_or_default()).collect();
        assert_eq!(names.first().unwrap(), "message_start");
        assert_eq!(names.last().unwrap(), "message_stop");
        assert!(names.iter().filter(|n| *n == "content_block_start").count() == 2);
        let md = evs.iter().find(|e| e.event.as_deref() == Some("message_delta")).unwrap();
        let v: Value = serde_json::from_str(&md.data).unwrap();
        assert_eq!(v["delta"]["stop_reason"], "tool_use");
        assert_eq!(v["usage"]["cache_read_input_tokens"], 7);
    }
}
