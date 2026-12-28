//! Reasoning effort across API formats.
//!
//! A client says how hard the model should think in its own format: `reasoning_effort`
//! (OpenAI Chat), `reasoning.effort` (Responses), `output_config.effort` or a thinking
//! budget (Anthropic), or `thinkingConfig` (Gemini). The gateway reads that request as
//! one level, fits it to the levels the target model accepts, and writes it back in the
//! provider's format. A level the model lacks becomes the nearest one it has, so a
//! harness can keep one setting across providers.

use serde_json::{json, Value};

use crate::meta::{ModelMeta, ReasoningMeta};
use crate::translate::Format;

/// Effort levels, weakest first.
pub const ORDER: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

fn rank(level: &str) -> Option<usize> {
    ORDER.iter().position(|l| *l == level)
}

fn from_budget(b: i64) -> &'static str {
    match b {
        i64::MIN..=0 => "none",
        1..=2048 => "low",
        2049..=8192 => "medium",
        8193..=24576 => "high",
        24577..=40000 => "xhigh",
        _ => "max",
    }
}

fn budget(level: &str) -> i64 {
    match level {
        "minimal" => 1024,
        "low" => 2048,
        "medium" => 8192,
        "high" => 16384,
        "xhigh" => 32000,
        "max" => 64000,
        _ => 0,
    }
}

/// The level a request asks for, in its own format. `None` means the client left it to
/// the provider, including Anthropic adaptive thinking and Gemini dynamic thinking.
pub fn requested(fmt: &Format, body: &Value) -> Option<String> {
    let s = |p: &str| body.pointer(p).and_then(|v| v.as_str()).map(str::to_lowercase);
    let level = match fmt {
        Format::Openai | Format::Ollama => s("/reasoning_effort").or_else(|| s("/reasoning/effort")),
        Format::OpenaiResponses => s("/reasoning/effort").or_else(|| s("/reasoning_effort")),
        Format::Claude => s("/output_config/effort").or_else(|| match s("/thinking/type").as_deref() {
            Some("disabled") => Some("none".into()),
            Some("enabled") => Some(from_budget(body.pointer("/thinking/budget_tokens").and_then(|v| v.as_i64()).unwrap_or(4096)).into()),
            _ => None,
        }),
        Format::Gemini => s("/generationConfig/thinkingConfig/thinkingLevel").or_else(|| match body.pointer("/generationConfig/thinkingConfig/thinkingBudget").and_then(|v| v.as_i64()) {
            Some(-1) | None => None,
            Some(b) => Some(from_budget(b).into()),
        }),
        Format::Unsupported(_) => None,
    };
    level.filter(|l| rank(l).is_some())
}

/// The level to send for `wanted`, given what the model accepts. With no levels on
/// record the request passes as is; otherwise the nearest accepted level wins, the
/// stronger one on a tie. A model that cannot turn reasoning off gets its weakest level
/// for `none`.
pub fn fit(wanted: &str, r: &ReasoningMeta) -> String {
    if r.levels.is_empty() || r.fixed.is_some() || r.levels.iter().any(|l| l == wanted) {
        return wanted.to_string();
    }
    let Some(w) = rank(wanted) else { return wanted.to_string() };
    r.levels
        .iter()
        .filter_map(|l| rank(l).map(|i| (i, l)))
        .min_by_key(|(i, _)| (i.abs_diff(w), usize::MAX - i))
        .map(|(_, l)| l.clone())
        .unwrap_or_else(|| wanted.to_string())
}

/// Outcome of [`apply`], for logs and response headers.
#[derive(Debug, Clone, PartialEq)]
pub enum Applied {
    /// The request set no level; the body is untouched.
    Untouched,
    /// The level sent upstream, which may differ from the one asked for.
    Level { asked: String, sent: String },
    /// The model does not reason, so the reasoning fields were removed.
    Removed,
}

/// Write the fitted level into a body already translated to `to`. `from` is the
/// client's format; when it matches `to` and the level needs no change, the client's
/// own fields are kept as sent.
pub fn apply(from: &Format, to: &Format, wanted: Option<&str>, meta: Option<&ModelMeta>, body: &mut Value) -> Applied {
    let Some(wanted) = wanted else { return Applied::Untouched };
    let Some(meta) = meta else { return Applied::Level { asked: wanted.into(), sent: wanted.into() } };
    let Some(r) = meta.reasoning.as_ref() else {
        if meta.stated_not_reasoning() {
            strip(to, body);
            return Applied::Removed;
        }
        return Applied::Level { asked: wanted.into(), sent: wanted.into() };
    };
    let mut sent = fit(wanted, r);
    if sent == "none" && r.always_on {
        sent = r.levels.iter().find(|l| *l != "none").cloned().unwrap_or(sent);
    }
    if from == to && sent == wanted {
        return Applied::Level { asked: wanted.into(), sent };
    }
    write(to, &sent, r, body);
    Applied::Level { asked: wanted.into(), sent }
}

fn obj(body: &mut Value, key: &str) -> Option<serde_json::Map<String, Value>> {
    body.get(key).and_then(|v| v.as_object()).cloned()
}

fn strip(to: &Format, body: &mut Value) {
    let Some(o) = body.as_object_mut() else { return };
    match to {
        Format::Openai | Format::Ollama => {
            o.remove("reasoning_effort");
            o.remove("reasoning");
        }
        Format::OpenaiResponses => {
            o.remove("reasoning");
        }
        Format::Claude => {
            o.remove("thinking");
            if let Some(oc) = o.get_mut("output_config").and_then(|v| v.as_object_mut()) {
                oc.remove("effort");
            }
        }
        Format::Gemini => {
            if let Some(gc) = o.get_mut("generationConfig").and_then(|v| v.as_object_mut()) {
                gc.remove("thinkingConfig");
            }
        }
        Format::Unsupported(_) => {}
    }
}

fn write(to: &Format, level: &str, r: &ReasoningMeta, body: &mut Value) {
    match to {
        Format::Openai | Format::Ollama => {
            if let Some(o) = body.as_object_mut() {
                o.remove("reasoning");
            }
            body["reasoning_effort"] = json!(level);
        }
        Format::OpenaiResponses => {
            let mut reasoning = obj(body, "reasoning").unwrap_or_default();
            reasoning.insert("effort".into(), json!(level));
            body["reasoning"] = Value::Object(reasoning);
            if let Some(o) = body.as_object_mut() {
                o.remove("reasoning_effort");
            }
        }
        Format::Claude => {
            let max = body.get("max_tokens").and_then(|v| v.as_i64()).unwrap_or(4096);
            let mut oc = obj(body, "output_config").unwrap_or_default();
            if level == "none" {
                oc.remove("effort");
                body["thinking"] = json!({"type": "disabled"});
            } else if !r.levels.is_empty() {
                oc.insert("effort".into(), json!(level));
                if r.adaptive {
                    body["thinking"] = json!({"type": "adaptive"});
                } else {
                    let b = budget(level).min(max - 1);
                    if b >= 1024 {
                        body["thinking"] = json!({"type": "enabled", "budget_tokens": b});
                    }
                }
            } else {
                let b = budget(level).min(max - 1);
                if b >= 1024 {
                    body["thinking"] = json!({"type": "enabled", "budget_tokens": b});
                } else if let Some(o) = body.as_object_mut() {
                    o.remove("thinking");
                }
            }
            if oc.is_empty() {
                if let Some(o) = body.as_object_mut() {
                    o.remove("output_config");
                }
            } else {
                body["output_config"] = Value::Object(oc);
            }
        }
        Format::Gemini => {
            let mut gc = obj(body, "generationConfig").unwrap_or_default();
            gc.insert("thinkingConfig".into(), json!({"thinkingBudget": budget(level), "includeThoughts": level != "none"}));
            body["generationConfig"] = Value::Object(gc);
        }
        Format::Unsupported(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(l: &[&str]) -> ReasoningMeta {
        ReasoningMeta { levels: l.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    fn meta(r: Option<ReasoningMeta>) -> ModelMeta {
        ModelMeta { reasoning: r, src: [("reasoning".to_string(), "x".to_string())].into(), ..Default::default() }
    }

    #[test]
    fn nearest_level_wins_and_ties_go_up() {
        let r = levels(&["low", "high", "max"]);
        assert_eq!(fit("medium", &r), "high");
        assert_eq!(fit("minimal", &r), "low");
        assert_eq!(fit("xhigh", &r), "max");
        assert_eq!(fit("none", &r), "low");
        assert_eq!(fit("max", &r), "max");
        assert_eq!(fit("high", &levels(&[])), "high", "unknown levels pass through");
    }

    #[test]
    fn each_format_reads_its_own_field() {
        assert_eq!(requested(&Format::Openai, &json!({"reasoning_effort": "High"})).as_deref(), Some("high"));
        assert_eq!(requested(&Format::OpenaiResponses, &json!({"reasoning": {"effort": "xhigh"}})).as_deref(), Some("xhigh"));
        assert_eq!(requested(&Format::Claude, &json!({"output_config": {"effort": "max"}})).as_deref(), Some("max"));
        assert_eq!(requested(&Format::Claude, &json!({"thinking": {"type": "enabled", "budget_tokens": 10000}})).as_deref(), Some("high"));
        assert_eq!(requested(&Format::Claude, &json!({"thinking": {"type": "disabled"}})).as_deref(), Some("none"));
        assert_eq!(requested(&Format::Claude, &json!({"thinking": {"type": "adaptive"}})), None);
        assert_eq!(requested(&Format::Gemini, &json!({"generationConfig": {"thinkingConfig": {"thinkingBudget": 0}}})).as_deref(), Some("none"));
        assert_eq!(requested(&Format::Gemini, &json!({"generationConfig": {"thinkingConfig": {"thinkingBudget": -1}}})), None);
        assert_eq!(requested(&Format::Openai, &json!({"reasoning_effort": "turbo"})), None);
    }

    #[test]
    fn claude_effort_models_get_output_config() {
        let mut r = levels(&["low", "medium", "high", "max"]);
        r.adaptive = true;
        let mut b = json!({"max_tokens": 8000, "thinking": {"type": "enabled", "budget_tokens": 16384}});
        let out = apply(&Format::Openai, &Format::Claude, Some("minimal"), Some(&meta(Some(r))), &mut b);
        assert_eq!(out, Applied::Level { asked: "minimal".into(), sent: "low".into() });
        assert_eq!(b["output_config"]["effort"], "low");
        assert_eq!(b["thinking"]["type"], "adaptive");
    }

    #[test]
    fn budget_only_claude_keeps_room_for_the_answer() {
        let mut b = json!({"max_tokens": 4000});
        apply(&Format::Openai, &Format::Claude, Some("max"), Some(&meta(Some(levels(&[])))), &mut b);
        assert_eq!(b["thinking"]["budget_tokens"], 3999);
        assert!(b.get("output_config").is_none());
    }

    #[test]
    fn same_format_and_accepted_level_stay_as_sent() {
        let mut b = json!({"reasoning": {"effort": "high", "summary": "detailed"}});
        apply(&Format::OpenaiResponses, &Format::OpenaiResponses, Some("high"), Some(&meta(Some(levels(&["low", "medium", "high"])))), &mut b);
        assert_eq!(b, json!({"reasoning": {"effort": "high", "summary": "detailed"}}));
        apply(&Format::OpenaiResponses, &Format::OpenaiResponses, Some("max"), Some(&meta(Some(levels(&["low", "medium", "high"])))), &mut b);
        assert_eq!(b, json!({"reasoning": {"effort": "high", "summary": "detailed"}}));
    }

    #[test]
    fn non_reasoning_models_lose_the_field_only_on_an_exact_listing() {
        let mut b = json!({"model": "m", "reasoning_effort": "high"});
        assert_eq!(apply(&Format::Openai, &Format::Openai, Some("high"), Some(&meta(None)), &mut b), Applied::Removed);
        assert!(b.get("reasoning_effort").is_none());
        let mut b = json!({"reasoning_effort": "high"});
        let via_maker = ModelMeta { maker: vec!["reasoning".into()], ..meta(None) };
        apply(&Format::Openai, &Format::Openai, Some("high"), Some(&via_maker), &mut b);
        assert_eq!(b["reasoning_effort"], "high");
    }

    #[test]
    fn always_on_models_do_not_turn_off() {
        let mut r = levels(&["low", "medium", "high"]);
        r.always_on = true;
        let mut b = json!({});
        apply(&Format::Openai, &Format::Gemini, Some("none"), Some(&meta(Some(r))), &mut b);
        assert_eq!(b["generationConfig"]["thinkingConfig"]["thinkingBudget"], 2048);
    }
}
