//! OpenAI Chat ↔ OpenAI Responses API (dipakai Codex).

use serde_json::{json, Value};
use std::collections::HashMap;

use super::{gen_id, now_secs, openai_chunk, text_of};
use crate::sse::{SseEvent, SseParser};
use crate::usage::Usage;

/// Rangkai stream Responses lengkap menjadi satu objek respons. `None` bila `bytes` bukan
/// stream Responses. Dengan `store: false` objek akhir bisa datang tanpa `output`, jadi
/// item dikumpulkan dari peristiwa `response.output_item.done`.
pub fn collect_stream(bytes: &[u8]) -> Option<Result<Value, String>> {
    let mut parser = SseParser::default();
    let mut events = parser.feed(bytes);
    events.extend(parser.finish());
    let mut items = Vec::new();
    let mut seen = false;
    for ev in events {
        let Ok(mut v) = serde_json::from_str::<Value>(&ev.data) else { continue };
        let ty = v.get("type").and_then(|t| t.as_str()).or(ev.event.as_deref()).unwrap_or("").to_string();
        seen |= ty.starts_with("response.") || ty == "error";
        match ty.as_str() {
            "response.output_item.done" => items.push(v["item"].take()),
            "response.completed" | "response.incomplete" => {
                let mut r = v["response"].take();
                if !r.get("output").and_then(|o| o.as_array()).is_some_and(|o| !o.is_empty()) {
                    r["output"] = json!(items);
                }
                return Some(Ok(r));
            }
            "response.failed" | "error" => {
                let msg = ["/response/error/message", "/error/message", "/message"].iter().find_map(|p| v.pointer(p).and_then(|m| m.as_str()));
                return Some(Err(msg.unwrap_or("upstream gagal tanpa keterangan").to_string()));
            }
            _ => {}
        }
    }
    seen.then(|| Err("stream upstream terputus sebelum selesai".into()))
}

fn content_to_chat(c: &Value) -> Value {
    match c {
        Value::Array(parts) => {
            let mut out = Vec::new();
            for p in parts {
                match p.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "input_text" | "output_text" | "text" => out.push(json!({"type": "text", "text": p.get("text").cloned().unwrap_or(json!(""))})),
                    "input_image" => {
                        let url = p.get("image_url").and_then(|v| v.as_str()).or_else(|| p.pointer("/image_url/url").and_then(|v| v.as_str())).unwrap_or("");
                        out.push(json!({"type": "image_url", "image_url": {"url": url}}));
                    }
                    _ => {}
                }
            }
            if out.iter().all(|p| p["type"] == "text") {
                json!(out.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<String>())
            } else {
                json!(out)
            }
        }
        other => json!(text_of(other)),
    }
}

/// Responses request → Chat request.
pub fn request_to_openai(body: Value) -> Value {
    let mut messages: Vec<Value> = Vec::new();
    if let Some(i) = body.get("instructions").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        messages.push(json!({"role": "system", "content": i}));
    }
    match body.get("input") {
        Some(Value::String(s)) => messages.push(json!({"role": "user", "content": s})),
        Some(Value::Array(items)) => {
            for it in items {
                let ty = it.get("type").and_then(|t| t.as_str()).unwrap_or(if it.get("role").is_some() { "message" } else { "" });
                match ty {
                    "message" => {
                        let role = match it.get("role").and_then(|r| r.as_str()).unwrap_or("user") {
                            "developer" => "system",
                            r => r,
                        };
                        messages.push(json!({"role": role, "content": content_to_chat(it.get("content").unwrap_or(&Value::Null))}));
                    }
                    "function_call" => {
                        let tc = json!({"id": it.get("call_id").cloned().unwrap_or(json!(gen_id("call_"))), "type": "function", "function": {"name": it.get("name"), "arguments": it.get("arguments").cloned().unwrap_or(json!("{}"))}});
                        let merge = messages.last().map(|m| m["role"] == "assistant" && m.get("tool_calls").is_some()).unwrap_or(false);
                        if merge {
                            if let Some(a) = messages.last_mut().and_then(|m| m.get_mut("tool_calls")).and_then(|t| t.as_array_mut()) {
                                a.push(tc);
                            }
                        } else {
                            messages.push(json!({"role": "assistant", "content": null, "tool_calls": [tc]}));
                        }
                    }
                    "function_call_output" => messages.push(json!({"role": "tool", "tool_call_id": it.get("call_id"), "content": text_of(it.get("output").unwrap_or(&Value::Null))})),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let mut out = json!({"model": body.get("model").cloned().unwrap_or(json!("")), "messages": messages});
    for (a, b) in [("max_output_tokens", "max_tokens"), ("temperature", "temperature"), ("top_p", "top_p"), ("stream", "stream"), ("user", "user")] {
        if let Some(v) = body.get(a) {
            out[b] = v.clone();
        }
    }
    if let Some(e) = body.pointer("/reasoning/effort") {
        out["reasoning_effort"] = e.clone();
    }
    let tools: Vec<Value> = body
        .get("tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.get("type").and_then(|x| x.as_str()) == Some("function"))
        .map(|t| json!({"type": "function", "function": {"name": t.get("name"), "description": t.get("description").cloned().unwrap_or(json!("")), "parameters": t.get("parameters").cloned().unwrap_or(json!({"type": "object"}))}}))
        .collect();
    if !tools.is_empty() {
        out["tools"] = json!(tools);
    }
    if let Some(tc) = body.get("tool_choice") {
        out["tool_choice"] = match tc {
            Value::Object(o) if o.get("name").is_some() => json!({"type": "function", "function": {"name": o["name"]}}),
            other => other.clone(),
        };
    }
    if out.get("stream").and_then(|v| v.as_bool()).unwrap_or(false) {
        out["stream_options"] = json!({"include_usage": true});
    }
    out
}

/// Chat request → Responses request.
pub fn request_from_openai(body: Value) -> Value {
    let mut instructions = Vec::new();
    let mut input = Vec::new();
    for m in body.get("messages").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user");
        let content = m.get("content").cloned().unwrap_or(Value::Null);
        match role {
            "system" | "developer" => instructions.push(text_of(&content)),
            "tool" => input.push(json!({"type": "function_call_output", "call_id": m.get("tool_call_id"), "output": text_of(&content)})),
            "assistant" => {
                let t = text_of(&content);
                if !t.is_empty() {
                    input.push(json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": t}]}));
                }
                for tc in m.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    input.push(json!({"type": "function_call", "call_id": tc.get("id"), "name": tc.pointer("/function/name"), "arguments": tc.pointer("/function/arguments").cloned().unwrap_or(json!("{}"))}));
                }
            }
            _ => {
                let parts: Vec<Value> = match &content {
                    Value::Array(ps) => ps
                        .iter()
                        .filter_map(|p| match p.get("type").and_then(|t| t.as_str()) {
                            Some("text") => Some(json!({"type": "input_text", "text": p.get("text")})),
                            Some("image_url") => Some(json!({"type": "input_image", "image_url": p.pointer("/image_url/url")})),
                            _ => None,
                        })
                        .collect(),
                    other => vec![json!({"type": "input_text", "text": text_of(other)})],
                };
                input.push(json!({"type": "message", "role": "user", "content": parts}));
            }
        }
    }
    let mut out = json!({"model": body.get("model").cloned().unwrap_or(json!("")), "input": input, "store": false});
    if !instructions.is_empty() {
        out["instructions"] = json!(instructions.join("\n\n"));
    }
    for (a, b) in [("max_tokens", "max_output_tokens"), ("max_completion_tokens", "max_output_tokens"), ("temperature", "temperature"), ("top_p", "top_p"), ("stream", "stream")] {
        if let Some(v) = body.get(a) {
            out[b] = v.clone();
        }
    }
    if let Some(e) = body.get("reasoning_effort") {
        out["reasoning"] = json!({"effort": e});
    }
    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        out["tools"] = json!(tools
            .iter()
            .filter_map(|t| t.get("function"))
            .map(|f| json!({"type": "function", "name": f.get("name"), "description": f.get("description").cloned().unwrap_or(json!("")), "parameters": f.get("parameters").cloned().unwrap_or(json!({"type": "object"}))}))
            .collect::<Vec<_>>());
    }
    out
}

/// Respons Responses → respons Chat.
pub fn response_to_openai(body: Value) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls = Vec::new();
    for it in body.get("output").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        match it.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "message" => {
                for c in it.get("content").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    if let Some(t) = c.get("text").and_then(|v| v.as_str()) {
                        text.push_str(t);
                    }
                }
            }
            "reasoning" => {
                for s in it.get("summary").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    reasoning.push_str(s.get("text").and_then(|v| v.as_str()).unwrap_or(""));
                }
            }
            "function_call" => calls.push(json!({"id": it.get("call_id"), "type": "function", "function": {"name": it.get("name"), "arguments": it.get("arguments").cloned().unwrap_or(json!("{}"))}})),
            _ => {}
        }
    }
    let mut msg = json!({"role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { json!(text) }});
    if !reasoning.is_empty() {
        msg["reasoning_content"] = json!(reasoning);
    }
    let finish = if !calls.is_empty() {
        "tool_calls"
    } else if body.get("status").and_then(|v| v.as_str()) == Some("incomplete") {
        "length"
    } else {
        "stop"
    };
    if !calls.is_empty() {
        msg["tool_calls"] = json!(calls);
    }
    json!({
        "id": body.get("id").cloned().unwrap_or(json!(gen_id("chatcmpl-"))),
        "object": "chat.completion",
        "created": now_secs(),
        "model": body.get("model").cloned().unwrap_or(json!("")),
        "choices": [{"index": 0, "message": msg, "finish_reason": finish}],
        "usage": Usage::from_responses(body.get("usage").unwrap_or(&Value::Null)).to_openai(),
    })
}

fn build_output(text: &str, msg_id: &str, calls: &[(String, String, String, String)]) -> Vec<Value> {
    let mut output = Vec::new();
    if !text.is_empty() {
        output.push(json!({"type": "message", "id": msg_id, "status": "completed", "role": "assistant", "content": [{"type": "output_text", "text": text, "annotations": []}]}));
    }
    for (item_id, call_id, name, args) in calls {
        output.push(json!({"type": "function_call", "id": item_id, "call_id": call_id, "name": name, "arguments": args, "status": "completed"}));
    }
    output
}

/// Respons Chat → respons Responses.
pub fn response_from_openai(body: Value) -> Value {
    let msg = body.pointer("/choices/0/message").cloned().unwrap_or(json!({}));
    let calls: Vec<(String, String, String, String)> = msg
        .get("tool_calls")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|tc| {
            (
                gen_id("fc_"),
                tc.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                tc.pointer("/function/name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                tc.pointer("/function/arguments").and_then(|v| v.as_str()).unwrap_or("{}").to_string(),
            )
        })
        .collect();
    let usage = Usage::from_openai(body.get("usage").unwrap_or(&Value::Null));
    let status = if body.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()) == Some("length") { "incomplete" } else { "completed" };
    json!({
        "id": gen_id("resp_"),
        "object": "response",
        "created_at": now_secs(),
        "status": status,
        "model": body.get("model").cloned().unwrap_or(json!("")),
        "output": build_output(&text_of(msg.get("content").unwrap_or(&Value::Null)), &gen_id("msg_"), &calls),
        "usage": usage.to_responses(),
    })
}

/// Stream Responses (upstream) → chunk Chat.
#[derive(Debug)]
pub struct ResponsesDecoder {
    id: String,
    model: String,
    started: bool,
    tool_by_output: HashMap<i64, i64>,
    next_tool: i64,
    pub usage: Usage,
    pub done: bool,
}

impl ResponsesDecoder {
    pub fn new(model: &str) -> Self {
        ResponsesDecoder { id: gen_id("chatcmpl-"), model: model.to_string(), started: false, tool_by_output: HashMap::new(), next_tool: 0, usage: Usage::default(), done: false }
    }

    pub fn on_event(&mut self, ev: &SseEvent) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else { return vec![] };
        let ty = v.get("type").and_then(|t| t.as_str()).or(ev.event.as_deref()).unwrap_or("").to_string();
        let mut out = Vec::new();
        if !self.started {
            self.started = true;
            out.push(openai_chunk(&self.id, &self.model, json!({"role": "assistant", "content": ""}), None));
        }
        match ty.as_str() {
            "response.output_text.delta" => out.push(openai_chunk(&self.id, &self.model, json!({"content": v.get("delta")}), None)),
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => out.push(openai_chunk(&self.id, &self.model, json!({"reasoning_content": v.get("delta")}), None)),
            "response.output_item.added" => {
                let item = v.get("item").cloned().unwrap_or(json!({}));
                if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                    let oi = v.get("output_index").and_then(|x| x.as_i64()).unwrap_or(0);
                    let ti = self.next_tool;
                    self.next_tool += 1;
                    self.tool_by_output.insert(oi, ti);
                    out.push(openai_chunk(&self.id, &self.model, json!({"tool_calls": [{"index": ti, "id": item.get("call_id"), "type": "function", "function": {"name": item.get("name"), "arguments": ""}}]}), None));
                }
            }
            "response.function_call_arguments.delta" => {
                let oi = v.get("output_index").and_then(|x| x.as_i64()).unwrap_or(0);
                let ti = self.tool_by_output.get(&oi).copied().unwrap_or(0);
                out.push(openai_chunk(&self.id, &self.model, json!({"tool_calls": [{"index": ti, "function": {"arguments": v.get("delta")}}]}), None));
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                self.done = true;
                if let Some(u) = v.pointer("/response/usage") {
                    self.usage.merge_max(&Usage::from_responses(u));
                }
                let finish = if self.next_tool > 0 { "tool_calls" } else if ty == "response.incomplete" { "length" } else { "stop" };
                let mut c = openai_chunk(&self.id, &self.model, json!({}), Some(finish));
                c["usage"] = self.usage.to_openai();
                out.push(c);
            }
            "error" => {
                self.done = true;
                out.push(json!({"error": v}));
            }
            _ => {}
        }
        out
    }
}

/// Chunk Chat → stream Responses (untuk klien Codex).
#[derive(Debug)]
pub struct ResponsesEncoder {
    resp_id: String,
    msg_id: String,
    model: String,
    seq: i64,
    started: bool,
    text: String,
    msg_open: bool,
    msg_index: i64,
    next_index: i64,
    calls: Vec<(i64, String, String, String, String)>,
    call_pos: HashMap<i64, usize>,
    finish: Option<String>,
}

impl ResponsesEncoder {
    pub fn new(model: &str) -> Self {
        ResponsesEncoder { resp_id: gen_id("resp_"), msg_id: gen_id("msg_"), model: model.to_string(), seq: 0, started: false, text: String::new(), msg_open: false, msg_index: 0, next_index: 0, calls: vec![], call_pos: HashMap::new(), finish: None }
    }

    fn ev(&mut self, ty: &str, mut data: Value) -> Vec<u8> {
        data["type"] = json!(ty);
        data["sequence_number"] = json!(self.seq);
        self.seq += 1;
        SseEvent::named(ty, data.to_string()).to_bytes()
    }

    fn base(&self, status: &str) -> Value {
        json!({"id": self.resp_id, "object": "response", "created_at": now_secs(), "status": status, "model": self.model, "output": []})
    }

    pub fn on_chunk(&mut self, chunk: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(err) = chunk.get("error") {
            out.extend(self.ev("error", json!({"error": err})));
            return out;
        }
        if !self.started {
            self.started = true;
            let b = self.base("in_progress");
            out.extend(self.ev("response.created", json!({"response": b.clone()})));
            out.extend(self.ev("response.in_progress", json!({"response": b})));
        }
        let Some(choice) = chunk.pointer("/choices/0").cloned() else { return out };
        let d = choice.get("delta").cloned().unwrap_or(json!({}));
        if let Some(t) = d.get("content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            if !self.msg_open {
                self.msg_open = true;
                self.msg_index = self.next_index;
                self.next_index += 1;
                let (id, idx) = (self.msg_id.clone(), self.msg_index);
                out.extend(self.ev("response.output_item.added", json!({"output_index": idx, "item": {"type": "message", "id": id, "status": "in_progress", "role": "assistant", "content": []}})));
                out.extend(self.ev("response.content_part.added", json!({"item_id": id, "output_index": idx, "content_index": 0, "part": {"type": "output_text", "text": "", "annotations": []}})));
            }
            self.text.push_str(t);
            let (id, idx) = (self.msg_id.clone(), self.msg_index);
            out.extend(self.ev("response.output_text.delta", json!({"item_id": id, "output_index": idx, "content_index": 0, "delta": t})));
        }
        for tc in d.get("tool_calls").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
            let ti = tc.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
            if !self.call_pos.contains_key(&ti) {
                let oi = self.next_index;
                self.next_index += 1;
                let item_id = gen_id("fc_");
                let call_id = tc.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| gen_id("call_"));
                let name = tc.pointer("/function/name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                self.call_pos.insert(ti, self.calls.len());
                self.calls.push((oi, item_id.clone(), call_id.clone(), name.clone(), String::new()));
                out.extend(self.ev("response.output_item.added", json!({"output_index": oi, "item": {"type": "function_call", "id": item_id, "call_id": call_id, "name": name, "arguments": "", "status": "in_progress"}})));
            }
            if let Some(a) = tc.pointer("/function/arguments").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let pos = self.call_pos[&ti];
                self.calls[pos].4.push_str(a);
                let (oi, item_id) = (self.calls[pos].0, self.calls[pos].1.clone());
                out.extend(self.ev("response.function_call_arguments.delta", json!({"item_id": item_id, "output_index": oi, "delta": a})));
            }
        }
        if let Some(f) = choice.get("finish_reason").and_then(|v| v.as_str()) {
            self.finish = Some(f.to_string());
        }
        out
    }

    pub fn finish(&mut self, usage: &Usage) -> Vec<u8> {
        let mut out = Vec::new();
        if !self.started {
            self.on_chunk(&json!({"choices": []}));
        }
        if self.msg_open {
            let (id, idx, text) = (self.msg_id.clone(), self.msg_index, self.text.clone());
            out.extend(self.ev("response.output_text.done", json!({"item_id": id, "output_index": idx, "content_index": 0, "text": text})));
            out.extend(self.ev("response.content_part.done", json!({"item_id": id, "output_index": idx, "content_index": 0, "part": {"type": "output_text", "text": text, "annotations": []}})));
            out.extend(self.ev("response.output_item.done", json!({"output_index": idx, "item": {"type": "message", "id": id, "status": "completed", "role": "assistant", "content": [{"type": "output_text", "text": text, "annotations": []}]}})));
        }
        for c in self.calls.clone() {
            out.extend(self.ev("response.function_call_arguments.done", json!({"item_id": c.1, "output_index": c.0, "arguments": c.4})));
            out.extend(self.ev("response.output_item.done", json!({"output_index": c.0, "item": {"type": "function_call", "id": c.1, "call_id": c.2, "name": c.3, "arguments": c.4, "status": "completed"}})));
        }
        let calls: Vec<(String, String, String, String)> = self.calls.iter().map(|c| (c.1.clone(), c.2.clone(), c.3.clone(), c.4.clone())).collect();
        let status = if self.finish.as_deref() == Some("length") { "incomplete" } else { "completed" };
        let mut resp = self.base(status);
        resp["output"] = json!(build_output(&self.text, &self.msg_id, &calls));
        resp["usage"] = usage.to_responses();
        let ty = if status == "incomplete" { "response.incomplete" } else { "response.completed" };
        out.extend(self.ev(ty, json!({"response": resp})));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::SseParser;

    #[test]
    fn request_items() {
        let r = json!({"model": "gpt-5", "instructions": "be brief", "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
            {"type": "function_call", "call_id": "c1", "name": "sh", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "ok"}
        ], "tools": [{"type": "function", "name": "sh", "parameters": {"type": "object"}}], "max_output_tokens": 10});
        let c = request_to_openai(r);
        assert_eq!(c["messages"][0]["content"], "be brief");
        assert_eq!(c["messages"][1]["content"], "hi");
        assert_eq!(c["messages"][2]["tool_calls"][0]["id"], "c1");
        assert_eq!(c["messages"][3]["role"], "tool");
        assert_eq!(c["max_tokens"], 10);
        let back = request_from_openai(c);
        assert_eq!(back["input"][1]["type"], "function_call");
        assert_eq!(back["instructions"], "be brief");
    }

    #[test]
    fn encoder_emits_completed_with_usage() {
        let mut e = ResponsesEncoder::new("m");
        let mut b = e.on_chunk(&openai_chunk("x", "m", json!({"content": "yo"}), None));
        b.extend(e.on_chunk(&openai_chunk("x", "m", json!({}), Some("stop"))));
        b.extend(e.finish(&Usage { input_tokens: 3, output_tokens: 1, ..Default::default() }));
        let evs = SseParser::default().feed(&b);
        let last = evs.last().unwrap();
        assert_eq!(last.event.as_deref(), Some("response.completed"));
        let v: Value = serde_json::from_str(&last.data).unwrap();
        assert_eq!(v["response"]["output"][0]["content"][0]["text"], "yo");
        assert_eq!(v["response"]["usage"]["input_tokens"], 3);
        let mut d = ResponsesDecoder::new("m");
        let chunks: Vec<Value> = evs.iter().flat_map(|e| d.on_event(e)).collect();
        assert_eq!(chunks.iter().filter_map(|c| c.pointer("/choices/0/delta/content").and_then(|v| v.as_str())).collect::<String>(), "yo");
        assert_eq!(d.usage.input_tokens, 3);
    }
}
