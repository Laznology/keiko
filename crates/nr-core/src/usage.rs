//! Akuntansi token yang dinormalisasi lintas format.
//!
//! Konvensi: `input_tokens` adalah total token prompt **termasuk** token cache
//! (seperti `prompt_tokens` OpenAI). `cache_read_tokens` dan `cache_write_tokens`
//! adalah bagian dari total itu. `reasoning_tokens` adalah bagian dari `output_tokens`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
}

fn n(v: &Value, path: &[&str]) -> i64 {
    let mut cur = v;
    for p in path {
        match cur.get(*p) {
            Some(x) => cur = x,
            None => return 0,
        }
    }
    cur.as_i64().unwrap_or(0)
}

impl Usage {
    pub fn total(&self) -> i64 {
        self.input_tokens + self.output_tokens
    }

    /// Token input yang ditagih harga input penuh.
    pub fn uncached_input(&self) -> i64 {
        (self.input_tokens - self.cache_read_tokens - self.cache_write_tokens).max(0)
    }

    pub fn is_empty(&self) -> bool {
        *self == Usage::default()
    }

    /// Gabungkan: nilai bukan nol pada `other` menimpa (untuk event stream bertahap).
    pub fn merge_max(&mut self, other: &Usage) {
        self.input_tokens = self.input_tokens.max(other.input_tokens);
        self.output_tokens = self.output_tokens.max(other.output_tokens);
        self.cache_read_tokens = self.cache_read_tokens.max(other.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.max(other.cache_write_tokens);
        self.reasoning_tokens = self.reasoning_tokens.max(other.reasoning_tokens);
    }

    /// Dari objek `usage` OpenAI Chat Completions.
    pub fn from_openai(u: &Value) -> Usage {
        Usage {
            input_tokens: n(u, &["prompt_tokens"]),
            output_tokens: n(u, &["completion_tokens"]),
            cache_read_tokens: n(u, &["prompt_tokens_details", "cached_tokens"]),
            cache_write_tokens: n(u, &["cache_creation_input_tokens"])
                .max(n(u, &["prompt_tokens_details", "cache_write_tokens"])),
            reasoning_tokens: n(u, &["completion_tokens_details", "reasoning_tokens"]),
        }
    }

    pub fn to_openai(&self) -> Value {
        let mut v = json!({
            "prompt_tokens": self.input_tokens,
            "completion_tokens": self.output_tokens,
            "total_tokens": self.total(),
            "prompt_tokens_details": {"cached_tokens": self.cache_read_tokens},
            "completion_tokens_details": {"reasoning_tokens": self.reasoning_tokens},
        });
        if self.cache_write_tokens > 0 {
            v["cache_creation_input_tokens"] = json!(self.cache_write_tokens);
        }
        v
    }

    /// Dari objek `usage` Anthropic Messages (input_tokens tidak termasuk cache).
    pub fn from_claude(u: &Value) -> Usage {
        let read = n(u, &["cache_read_input_tokens"]);
        let write = n(u, &["cache_creation_input_tokens"]);
        Usage {
            input_tokens: n(u, &["input_tokens"]) + read + write,
            output_tokens: n(u, &["output_tokens"]),
            cache_read_tokens: read,
            cache_write_tokens: write,
            reasoning_tokens: 0,
        }
    }

    pub fn to_claude(&self) -> Value {
        json!({
            "input_tokens": self.uncached_input(),
            "output_tokens": self.output_tokens,
            "cache_read_input_tokens": self.cache_read_tokens,
            "cache_creation_input_tokens": self.cache_write_tokens,
        })
    }

    /// Dari `usageMetadata` Gemini (candidatesTokenCount tidak termasuk thoughts).
    pub fn from_gemini(u: &Value) -> Usage {
        let thoughts = n(u, &["thoughtsTokenCount"]);
        Usage {
            input_tokens: n(u, &["promptTokenCount"]),
            output_tokens: n(u, &["candidatesTokenCount"]) + thoughts,
            cache_read_tokens: n(u, &["cachedContentTokenCount"]),
            cache_write_tokens: 0,
            reasoning_tokens: thoughts,
        }
    }

    pub fn to_gemini(&self) -> Value {
        json!({
            "promptTokenCount": self.input_tokens,
            "candidatesTokenCount": self.output_tokens - self.reasoning_tokens,
            "thoughtsTokenCount": self.reasoning_tokens,
            "cachedContentTokenCount": self.cache_read_tokens,
            "totalTokenCount": self.total(),
        })
    }

    /// Dari `usage` OpenAI Responses API.
    pub fn from_responses(u: &Value) -> Usage {
        Usage {
            input_tokens: n(u, &["input_tokens"]),
            output_tokens: n(u, &["output_tokens"]),
            cache_read_tokens: n(u, &["input_tokens_details", "cached_tokens"]),
            cache_write_tokens: 0,
            reasoning_tokens: n(u, &["output_tokens_details", "reasoning_tokens"]),
        }
    }

    pub fn to_responses(&self) -> Value {
        json!({
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "total_tokens": self.total(),
            "input_tokens_details": {"cached_tokens": self.cache_read_tokens},
            "output_tokens_details": {"reasoning_tokens": self.reasoning_tokens},
        })
    }

    /// Dari respons Ollama native.
    pub fn from_ollama(v: &Value) -> Usage {
        Usage {
            input_tokens: n(v, &["prompt_eval_count"]),
            output_tokens: n(v, &["eval_count"]),
            ..Default::default()
        }
    }
}

/// Estimasi kasar jumlah token (4 karakter ≈ 1 token), dipakai untuk
/// `/v1/messages/count_tokens` dan pengecekan TPM sebelum request.
pub fn estimate_tokens(v: &Value) -> i64 {
    fn chars(v: &Value) -> usize {
        match v {
            Value::String(s) => s.chars().count(),
            Value::Array(a) => a.iter().map(chars).sum(),
            Value::Object(o) => o
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "data" | "image_url" | "source"))
                .map(|(_, v)| chars(v))
                .sum(),
            _ => 0,
        }
    }
    (chars(v) as i64 + 3) / 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_cache_tokens_are_added_to_input() {
        let u = Usage::from_claude(&json!({"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 20}));
        assert_eq!(u.input_tokens, 130);
        assert_eq!(u.uncached_input(), 10);
        assert_eq!(u.cache_read_tokens, 100);
        assert_eq!(u.cache_write_tokens, 20);
        assert_eq!(Usage::from_claude(&u.to_claude()), u);
    }

    #[test]
    fn openai_roundtrip() {
        let u = Usage::from_openai(&json!({"prompt_tokens": 50, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 30}, "completion_tokens_details": {"reasoning_tokens": 3}}));
        assert_eq!(u.cache_read_tokens, 30);
        assert_eq!(u.reasoning_tokens, 3);
        assert_eq!(Usage::from_openai(&u.to_openai()), u);
    }

    #[test]
    fn gemini_thoughts_count_as_output() {
        let u = Usage::from_gemini(&json!({"promptTokenCount": 9, "candidatesTokenCount": 4, "thoughtsTokenCount": 6, "cachedContentTokenCount": 2}));
        assert_eq!(u.output_tokens, 10);
        assert_eq!(u.reasoning_tokens, 6);
        assert_eq!(Usage::from_gemini(&u.to_gemini()), u);
    }

    #[test]
    fn estimate() {
        assert_eq!(estimate_tokens(&json!({"messages": [{"role": "user", "content": "abcdefgh"}]})), 3);
    }
}
