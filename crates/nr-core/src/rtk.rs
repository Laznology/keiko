//! Penghemat token RTK: memampatkan isi `tool_result` sebelum dikirim ke upstream.
//! Porting sebagian dari open-sse/rtk/: tahap normalize (ANSI, redraw `\r`,
//! spasi di akhir baris), filter `dedup-log`, dan pemotongan kepala/ekor untuk
//! keluaran yang sangat panjang. Semua bersifat fail-open: hasil yang tidak lebih
//! pendek dari aslinya dibuang. Hasil tool baca berkas tidak pernah diubah.

use serde_json::Value;
use std::collections::HashMap;

pub const MIN_COMPRESS_CHARS: usize = 400;
pub const HEAD_TAIL_CAP_CHARS: usize = 60_000;

const READ_TOOLS: &[&str] = &["read", "read_file", "readfile", "read_file_v2", "view", "view_file"];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub hits: usize,
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            match it.peek() {
                Some('[') => {
                    it.next();
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    it.next();
                    while let Some(d) = it.next() {
                        if d == '\x07' {
                            break;
                        }
                        if d == '\x1b' && it.peek() == Some(&'\\') {
                            it.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn normalize(text: &str) -> String {
    let base = if text.contains('\x1b') { strip_ansi(text) } else { text.to_string() };
    base.split('\n')
        .map(|l| {
            let l = l.strip_suffix('\r').unwrap_or(l);
            let l = match l.rfind('\r') {
                Some(i) => &l[i + 1..],
                None => l,
            };
            l.trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn dedup_log(input: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut prev: Option<&str> = None;
    let mut run = 0usize;
    let mut blank = 0usize;
    let flush = |out: &mut Vec<String>, prev: Option<&str>, run: usize| {
        if prev.is_some() && run > 1 {
            out.push(format!("  ... ({} duplicate lines)", run - 1));
        }
    };
    for line in input.split('\n') {
        if line.trim().is_empty() {
            if blank < 1 {
                out.push(line.to_string());
            }
            blank += 1;
            flush(&mut out, prev, run);
            prev = None;
            run = 0;
            continue;
        }
        blank = 0;
        if Some(line) == prev {
            run += 1;
            continue;
        }
        flush(&mut out, prev, run);
        out.push(line.to_string());
        prev = Some(line);
        run = 1;
    }
    flush(&mut out, prev, run);
    out.join("\n")
}

pub fn head_tail(input: &str, cap: usize) -> String {
    let chars: Vec<char> = input.chars().collect();
    if chars.len() <= cap {
        return input.to_string();
    }
    let half = cap / 2;
    let head: String = chars[..half].iter().collect();
    let tail: String = chars[chars.len() - half..].iter().collect();
    format!("{head}\n... [{} chars omitted by 9router-rs token saver] ...\n{tail}", chars.len() - cap)
}

/// Kompres satu teks hasil tool. Mengembalikan `None` bila tidak ada penghematan.
pub fn compress_text(text: &str) -> Option<String> {
    if text.len() < MIN_COMPRESS_CHARS {
        return None;
    }
    let out = head_tail(&dedup_log(&normalize(text)), HEAD_TAIL_CAP_CHARS);
    if out.len() < text.len() { Some(out) } else { None }
}

fn tool_names(items: &[Value]) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for msg in items {
        if let Some(blocks) = msg.get("content").and_then(|c| c.as_array()) {
            for b in blocks {
                if b.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                    if let (Some(id), Some(n)) = (b.get("id").and_then(|x| x.as_str()), b.get("name").and_then(|x| x.as_str())) {
                        m.insert(id.to_string(), n.to_string());
                    }
                }
            }
        }
        if let Some(calls) = msg.get("tool_calls").and_then(|c| c.as_array()) {
            for c in calls {
                if let (Some(id), Some(n)) = (c.get("id").and_then(|x| x.as_str()), c.pointer("/function/name").and_then(|x| x.as_str())) {
                    m.insert(id.to_string(), n.to_string());
                }
            }
        }
        if msg.get("type").and_then(|t| t.as_str()) == Some("function_call") {
            if let (Some(id), Some(n)) = (msg.get("call_id").and_then(|x| x.as_str()), msg.get("name").and_then(|x| x.as_str())) {
                m.insert(id.to_string(), n.to_string());
            }
        }
    }
    m
}

fn is_read(names: &HashMap<String, String>, id: Option<&str>) -> bool {
    id.and_then(|i| names.get(i)).map(|n| READ_TOOLS.contains(&n.to_lowercase().as_str())).unwrap_or(false)
}

fn apply(v: &mut Value, stats: &mut Stats) {
    match v {
        Value::String(s) => {
            if let Some(c) = compress_text(s) {
                stats.bytes_before += s.len();
                stats.bytes_after += c.len();
                stats.hits += 1;
                *s = c;
            }
        }
        Value::Array(a) => {
            for b in a {
                if b.get("type").and_then(|t| t.as_str()) == Some("text") {
                    if let Some(t) = b.get_mut("text") {
                        apply(t, stats);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Kompres pesan di body (format OpenAI Chat, Claude Messages atau Responses `input`).
pub fn compress_body(body: &mut Value) -> Stats {
    let mut stats = Stats::default();
    let key = if body.get("messages").map(|m| m.is_array()).unwrap_or(false) { "messages" } else { "input" };
    let Some(items) = body.get_mut(key).and_then(|m| m.as_array_mut()) else { return stats };
    let names = tool_names(items);
    for msg in items.iter_mut() {
        if msg.get("role").and_then(|r| r.as_str()) == Some("tool") {
            let id = msg.get("tool_call_id").and_then(|x| x.as_str()).map(|s| s.to_string());
            if !is_read(&names, id.as_deref()) {
                if let Some(c) = msg.get_mut("content") {
                    apply(c, &mut stats);
                }
            }
            continue;
        }
        if msg.get("type").and_then(|t| t.as_str()) == Some("function_call_output") {
            let id = msg.get("call_id").and_then(|x| x.as_str()).map(|s| s.to_string());
            if !is_read(&names, id.as_deref()) {
                if let Some(c) = msg.get_mut("output") {
                    apply(c, &mut stats);
                }
            }
            continue;
        }
        if let Some(blocks) = msg.get_mut("content").and_then(|c| c.as_array_mut()) {
            for b in blocks.iter_mut() {
                if b.get("type").and_then(|t| t.as_str()) == Some("tool_result") {
                    let id = b.get("tool_use_id").and_then(|x| x.as_str()).map(|s| s.to_string());
                    if !is_read(&names, id.as_deref()) {
                        if let Some(c) = b.get_mut("content") {
                            apply(c, &mut stats);
                        }
                    }
                }
            }
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dedup_collapses_runs() {
        assert_eq!(dedup_log("a\na\na\nb"), "a\n  ... (2 duplicate lines)\nb");
    }

    #[test]
    fn normalize_strips_ansi_and_redraws() {
        assert_eq!(normalize("\x1b[31mred\x1b[0m  \n10%\r50%\r100%"), "red\n100%");
    }

    #[test]
    fn compresses_tool_results_but_not_reads() {
        let log = "same line\n".repeat(200);
        let mut body = json!({"messages": [
            {"role": "assistant", "tool_calls": [{"id": "1", "function": {"name": "bash"}}, {"id": "2", "function": {"name": "read_file"}}]},
            {"role": "tool", "tool_call_id": "1", "content": log},
            {"role": "tool", "tool_call_id": "2", "content": log}
        ]});
        let st = compress_body(&mut body);
        assert_eq!(st.hits, 1);
        assert!(body["messages"][1]["content"].as_str().unwrap().len() < 100);
        assert_eq!(body["messages"][2]["content"].as_str().unwrap().len(), log.len());
    }

    #[test]
    fn claude_tool_result_blocks() {
        let log = "x\n".repeat(400);
        let mut body = json!({"messages": [{"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": log}]}]});
        assert_eq!(compress_body(&mut body).hits, 1);
    }
}
