//! Resolusi nama model (padanan open-sse/services/model.js).
//!
//! Urutan:
//! 1. Penanda konteks seperti `[1m]` dibuang.
//! 2. `prefix/model` → bila prefix dikenal katalog (id/alias/provider node), langsung ke provider itu.
//! 3. Nama tanpa `/` (atau prefix tak dikenal): combo → alias model → tebakan dari awalan nama.

use std::collections::{HashMap, HashSet};

use crate::catalog::Catalog;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    Combo(String),
    Direct { provider: String, model: String },
}

pub fn strip_markers(model: &str) -> String {
    let mut m = model.trim().to_string();
    while let Some(start) = m.rfind('[') {
        if m.ends_with(']') {
            m.truncate(start);
            m = m.trim_end().to_string();
        } else {
            break;
        }
    }
    m
}

pub fn guess_provider(model: &str) -> &'static str {
    let l = model.to_lowercase();
    if l.starts_with("us.anthropic.") || l.starts_with("anthropic.") {
        "bedrock"
    } else if l.starts_with("claude-") {
        "anthropic"
    } else if l.starts_with("gemini-") || l.starts_with("gemma-") {
        "gemini"
    } else if l.starts_with("deepseek") {
        "deepseek"
    } else if l.starts_with("grok-") {
        "xai"
    } else if l.starts_with("mistral") || l.starts_with("codestral") {
        "mistral"
    } else if l.starts_with("glm-") {
        "glm"
    } else {
        "openai"
    }
}

pub fn resolve(
    raw: &str,
    catalog: &Catalog,
    aliases: &HashMap<String, String>,
    combos: &HashSet<String>,
) -> Resolved {
    resolve_depth(raw, catalog, aliases, combos, 0)
}

fn resolve_depth(
    raw: &str,
    catalog: &Catalog,
    aliases: &HashMap<String, String>,
    combos: &HashSet<String>,
    depth: u8,
) -> Resolved {
    let m = strip_markers(raw);
    if combos.contains(&m) {
        return Resolved::Combo(m);
    }
    if depth < 4 {
        if let Some(target) = aliases.get(&m) {
            return resolve_depth(target, catalog, aliases, combos, depth + 1);
        }
    }
    if let Some((prefix, rest)) = m.split_once('/') {
        if let Some(p) = catalog.get(prefix) {
            return Resolved::Direct { provider: p.id.clone(), model: rest.to_string() };
        }
    }
    let p = guess_provider(&m);
    let provider = catalog.get(p).map(|x| x.id.clone()).unwrap_or_else(|| p.to_string());
    Resolved::Direct { provider, model: m }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat() -> Catalog {
        Catalog::embedded()
    }

    #[test]
    fn strips_context_marker() {
        assert_eq!(strip_markers("claude-opus-4-6[1m]"), "claude-opus-4-6");
        assert_eq!(strip_markers("gpt-4o"), "gpt-4o");
    }

    #[test]
    fn prefix_resolution() {
        let r = resolve("openrouter/meta/llama-3", &cat(), &HashMap::new(), &HashSet::new());
        assert_eq!(r, Resolved::Direct { provider: "openrouter".into(), model: "meta/llama-3".into() });
    }

    #[test]
    fn combo_and_alias_and_guess() {
        let mut combos = HashSet::new();
        combos.insert("utama".to_string());
        let mut aliases = HashMap::new();
        aliases.insert("fast".to_string(), "openrouter/x".to_string());
        assert_eq!(resolve("utama", &cat(), &aliases, &combos), Resolved::Combo("utama".into()));
        assert_eq!(
            resolve("fast", &cat(), &aliases, &combos),
            Resolved::Direct { provider: "openrouter".into(), model: "x".into() }
        );
        match resolve("claude-sonnet-4-6", &cat(), &aliases, &combos) {
            Resolved::Direct { provider, .. } => assert_eq!(provider, "anthropic"),
            _ => panic!(),
        }
    }
}
