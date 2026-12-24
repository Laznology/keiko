//! Tabel harga ($ per 1 juta token) dan perhitungan biaya.
//!
//! Urutan pencarian sama dengan open-sse/providers/pricing.js:
//! override pengguna → harga per provider → namespace gratis → harga model kanonik → pola glob.
//! Biaya disimpan sebagai mikro-USD (1e-6 USD) bertipe i64. Karena harga per
//! 1 juta token, `mikro-USD = token × harga`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::usage::Usage;

pub const EMBEDDED_PRICING: &str = include_str!("../../../catalog/pricing.json");

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Price {
    #[serde(default)]
    pub input: f64,
    #[serde(default)]
    pub output: f64,
    #[serde(default)]
    pub cached: f64,
    #[serde(default)]
    pub reasoning: f64,
    #[serde(default)]
    pub cache_creation: f64,
}

#[derive(Debug, Clone, Deserialize)]
struct PatternEntry {
    pattern: String,
    pricing: Price,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[allow(non_snake_case)]
struct RawPricing {
    #[serde(default)]
    FREE_MODEL_NAMESPACES: Vec<String>,
    #[serde(default)]
    MODEL_PRICING: HashMap<String, Price>,
    #[serde(default)]
    PROVIDER_PRICING: HashMap<String, HashMap<String, Price>>,
    #[serde(default)]
    PATTERN_PRICING: Vec<PatternEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct PricingTable {
    free_namespaces: Vec<String>,
    model: HashMap<String, Price>,
    provider: HashMap<String, HashMap<String, Price>>,
    patterns: Vec<(String, Price)>,
    /// Override dari database (tabel `pricing_overrides`), termasuk harga model kustom.
    pub overrides: HashMap<(String, String), Price>,
}

/// Pencocokan glob sederhana dengan `*`.
pub fn glob_match(pattern: &str, s: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = s.chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == t[ti] || p[pi] == '?') {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

impl PricingTable {
    pub fn embedded() -> Self {
        Self::from_json(EMBEDDED_PRICING).expect("catalog/pricing.json valid")
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        let raw: RawPricing = serde_json::from_str(s)?;
        Ok(PricingTable {
            free_namespaces: raw.FREE_MODEL_NAMESPACES,
            model: raw.MODEL_PRICING,
            provider: raw.PROVIDER_PRICING,
            patterns: raw.PATTERN_PRICING.into_iter().map(|p| (p.pattern, p.pricing)).collect(),
            overrides: HashMap::new(),
        })
    }

    pub fn lookup(&self, provider: &str, model: &str) -> Option<Price> {
        if let Some(p) = self.overrides.get(&(provider.to_string(), model.to_string())) {
            return Some(*p);
        }
        if let Some(p) = self.provider.get(provider).and_then(|m| m.get(model)) {
            return Some(*p);
        }
        let lower = model.to_lowercase();
        if self.free_namespaces.iter().any(|ns| lower.starts_with(ns)) {
            return Some(Price::default());
        }
        let candidates = [model.to_string(), model.rsplit('/').next().unwrap_or(model).to_string()];
        for c in &candidates {
            if let Some(p) = self.model.get(c) {
                return Some(*p);
            }
        }
        for c in &candidates {
            for (pat, price) in &self.patterns {
                if glob_match(pat, c) {
                    return Some(*price);
                }
            }
        }
        if lower.ends_with(":free") || lower.contains("-free") {
            return Some(Price::default());
        }
        None
    }

    /// Biaya dalam mikro-USD.
    pub fn cost_micros(&self, provider: &str, model: &str, u: &Usage) -> i64 {
        match self.lookup(provider, model) {
            Some(p) => cost_micros(&p, u),
            None => 0,
        }
    }

    /// Estimasi harga satuan (input+output) untuk strategi `cheapest`.
    pub fn unit_cost(&self, provider: &str, model: &str) -> f64 {
        self.lookup(provider, model).map(|p| p.input + p.output).unwrap_or(f64::MAX / 4.0)
    }
}

pub fn cost_micros(p: &Price, u: &Usage) -> i64 {
    let reasoning_price = if p.reasoning > 0.0 { p.reasoning } else { p.output };
    let cached_price = if p.cached > 0.0 { p.cached } else { p.input };
    let write_price = if p.cache_creation > 0.0 { p.cache_creation } else { p.input };
    let plain_output = (u.output_tokens - u.reasoning_tokens).max(0) as f64;
    let c = u.uncached_input() as f64 * p.input
        + u.cache_read_tokens as f64 * cached_price
        + u.cache_write_tokens as f64 * write_price
        + plain_output * p.output
        + u.reasoning_tokens as f64 * reasoning_price;
    c.round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob() {
        assert!(glob_match("claude-*", "claude-sonnet-4"));
        assert!(glob_match("*-codex-mini-*", "gpt-5-codex-mini-x"));
        assert!(!glob_match("claude-*", "gpt"));
    }

    #[test]
    fn cost_with_cache() {
        let p = Price { input: 3.0, output: 15.0, cached: 0.3, reasoning: 15.0, cache_creation: 3.75 };
        let u = Usage { input_tokens: 1_000_000 + 2_000_000 + 1_000_000, output_tokens: 1_000_000, cache_read_tokens: 2_000_000, cache_write_tokens: 1_000_000, reasoning_tokens: 0 };
        assert_eq!(cost_micros(&p, &u), 3_000_000 + 600_000 + 3_750_000 + 15_000_000);
    }

    #[test]
    fn embedded_lookup() {
        let t = PricingTable::embedded();
        assert!(t.lookup("anthropic", "claude-sonnet-4-6").is_some());
        assert!(t.lookup("openrouter", "anthropic/claude-sonnet-4-6").is_some());
        assert!(t.lookup("x", "claude-sonnet-99").is_some());
        assert_eq!(t.lookup("x", "cline-free/foo"), Some(Price::default()));
        let mut t2 = t.clone();
        t2.overrides.insert(("mylab".into(), "llama".into()), Price { input: 1.0, output: 2.0, ..Default::default() });
        let u = Usage { input_tokens: 10, output_tokens: 10, ..Default::default() };
        assert_eq!(t2.cost_micros("mylab", "llama", &u), 30);
    }
}
