//! Penghitung token untuk kalkulator di dashboard.
//!
//! Model OpenAI dihitung persis dengan tokenizer BPE miliknya (`o200k_base` atau
//! `cl100k_base`). Tokenizer model lain tidak dipublikasikan dalam bentuk yang bisa
//! dipakai di sini, jadi hitungannya diperkirakan dengan `o200k_base` dan ditandai
//! sebagai perkiraan.

use serde::Serialize;
use serde_json::Value;
use tiktoken_rs::{cl100k_base_singleton, o200k_base_singleton, CoreBPE};

/// Hasil hitung token.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TokenCount {
    pub tokens: i64,
    /// `true` bila tokenizer yang dipakai sama dengan milik model itu.
    pub exact: bool,
    /// Nama tokenizer yang dipakai untuk menghitung.
    pub encoding: &'static str,
}

/// Tokenizer persis untuk nama model OpenAI, atau `None` bila modelnya bukan milik OpenAI.
pub fn exact_encoding(model: &str) -> Option<&'static str> {
    let m = model.rsplit('/').next().unwrap_or(model).to_lowercase();
    let starts = |p: &[&str]| p.iter().any(|x| m.starts_with(x));
    if starts(&["gpt-4o", "gpt-4.1", "gpt-4.5", "gpt-5", "gpt-oss", "chatgpt-4o", "o1", "o3", "o4", "codex-"]) {
        Some("o200k_base")
    } else if starts(&["gpt-4", "gpt-3.5", "gpt-35", "text-embedding-3", "text-embedding-ada-002"]) {
        Some("cl100k_base")
    } else {
        None
    }
}

fn bpe(encoding: &str) -> &'static CoreBPE {
    if encoding == "cl100k_base" {
        cl100k_base_singleton()
    } else {
        o200k_base_singleton()
    }
}

fn pick(model: &str) -> (&'static str, bool) {
    match exact_encoding(model) {
        Some(e) => (e, true),
        None => ("o200k_base", false),
    }
}

/// Token dalam teks polos.
pub fn count_text(model: &str, text: &str) -> TokenCount {
    let (encoding, exact) = pick(model);
    TokenCount { tokens: bpe(encoding).encode_with_special_tokens(text).len() as i64, exact, encoding }
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join(""),
        _ => String::new(),
    }
}

/// Token input untuk daftar pesan chat OpenAI, termasuk tambahan per pesan seperti yang
/// dihitung OpenAI (3 token per pesan, 1 untuk `name`, 3 untuk awalan balasan). Gambar
/// dan file tidak ikut dihitung.
pub fn count_messages(model: &str, messages: &[Value]) -> TokenCount {
    let (encoding, exact) = pick(model);
    let enc = bpe(encoding);
    let mut tokens = 3i64;
    for m in messages {
        tokens += 3;
        for field in ["role", "name"] {
            if let Some(s) = m.get(field).and_then(|v| v.as_str()) {
                tokens += enc.encode_with_special_tokens(s).len() as i64 + i64::from(field == "name");
            }
        }
        tokens += enc.encode_with_special_tokens(&content_text(&m["content"])).len() as i64;
    }
    TokenCount { tokens, exact, encoding }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn openai_models_are_exact_and_others_are_estimates() {
        assert_eq!(exact_encoding("openai/gpt-4o-mini"), Some("o200k_base"));
        assert_eq!(exact_encoding("gpt-4-turbo"), Some("cl100k_base"));
        assert_eq!(exact_encoding("anthropic/claude-sonnet-4-6"), None);
        let c = count_text("claude-sonnet-4-6", "halo dunia");
        assert!(!c.exact && c.tokens > 0);
    }

    #[test]
    fn known_counts_match_openai() {
        assert_eq!(count_text("gpt-4o", "Hello, world!").tokens, 4);
        assert_eq!(count_text("gpt-4", "Hello, world!").tokens, 4);
        let msgs = [json!({"role": "system", "content": "You are helpful."}), json!({"role": "user", "content": "Hi"})];
        let n = count_messages("gpt-4o", &msgs);
        let body: i64 = ["system", "You are helpful.", "user", "Hi"].iter().map(|s| count_text("gpt-4o", s).tokens).sum();
        assert_eq!(n.tokens, body + 3 + 3 * 2);
        assert!(n.exact);
    }
}
