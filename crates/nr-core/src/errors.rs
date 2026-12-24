//! Klasifikasi error upstream → keputusan fallback dan cooldown.
//! Porting langsung dari open-sse/config/errorConfig.js.

pub const BACKOFF_BASE_MS: u64 = 2_000;
pub const BACKOFF_MAX_MS: u64 = 5 * 60 * 1000;
pub const BACKOFF_MAX_LEVEL: u32 = 15;
pub const TRANSIENT_COOLDOWN_MS: u64 = 30 * 1000;
pub const MAX_RATE_LIMIT_COOLDOWN_MS: u64 = 30 * 60 * 1000;
const LONG: u64 = 2 * 60 * 1000;
const SHORT: u64 = 5 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Rate limit: pindah akun, backoff eksponensial.
    Backoff,
    /// Pindah akun, cooldown tetap.
    Cooldown(u64),
    /// Error milik request (mis. konteks terlalu panjang). Akun tidak di-cooldown,
    /// tetapi anggota combo berikutnya boleh dicoba.
    RequestScoped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub action: Action,
    /// Cooldown hanya untuk pasangan (akun, model), bukan seluruh akun.
    pub model_scoped: bool,
}

struct Rule {
    provider: Option<&'static str>,
    text: Option<&'static str>,
    status: Option<u16>,
    action: Action,
    model_scoped: bool,
}

const fn t(text: &'static str, action: Action) -> Rule {
    Rule { provider: None, text: Some(text), status: None, action, model_scoped: false }
}
const fn s(status: u16, action: Action) -> Rule {
    Rule { provider: None, text: None, status: Some(status), action, model_scoped: false }
}

static RULES: &[Rule] = &[
    Rule { provider: Some("codex"), text: Some("model is not supported when using codex with a chatgpt account"), status: None, action: Action::Cooldown(MAX_RATE_LIMIT_COOLDOWN_MS), model_scoped: false },
    Rule { provider: Some("codebuddy-intl"), text: Some("request illegal"), status: None, action: Action::Backoff, model_scoped: false },
    Rule { provider: Some("codebuddy-intl"), text: Some("conversation id missing"), status: None, action: Action::Backoff, model_scoped: false },
    Rule { provider: Some("nvidia"), text: Some("degraded"), status: None, action: Action::Cooldown(15 * 60 * 1000), model_scoped: true },
    t("no credentials", Action::Cooldown(LONG)),
    t("request not allowed", Action::Cooldown(SHORT)),
    t("improperly formed request", Action::Cooldown(LONG)),
    t("rate limit", Action::Backoff),
    t("too many requests", Action::Backoff),
    t("rate_limit_exceeded", Action::Backoff),
    t("tokens per minute", Action::Backoff),
    t("requests per minute", Action::Backoff),
    t("exceeded your current quota", Action::Backoff),
    t("quota exceeded", Action::Backoff),
    t("insufficient credit", Action::Backoff),
    t("credit balance is too low", Action::Backoff),
    t("capacity", Action::Backoff),
    t("overloaded", Action::Backoff),
    s(401, Action::Cooldown(LONG)),
    s(402, Action::Cooldown(LONG)),
    s(403, Action::Cooldown(LONG)),
    s(404, Action::Cooldown(LONG)),
    s(429, Action::Backoff),
];

/// Klasifikasi error. `status` 0 berarti error jaringan.
pub fn classify(provider: &str, status: u16, body: &str) -> Decision {
    let lower = body.to_lowercase();
    for r in RULES.iter().filter(|r| r.text.is_some()) {
        if let Some(p) = r.provider {
            if p != provider {
                continue;
            }
        }
        if lower.contains(r.text.unwrap()) {
            return Decision { action: r.action, model_scoped: r.model_scoped };
        }
    }
    for r in RULES.iter().filter(|r| r.status.is_some()) {
        if r.status == Some(status) {
            return Decision { action: r.action, model_scoped: r.model_scoped };
        }
    }
    if (400..500).contains(&status) {
        return Decision { action: Action::RequestScoped, model_scoped: false };
    }
    Decision { action: Action::Cooldown(TRANSIENT_COOLDOWN_MS), model_scoped: false }
}

/// Durasi backoff untuk level tertentu (level 0 = 2 detik).
pub fn backoff_ms(level: u32) -> u64 {
    let lvl = level.min(BACKOFF_MAX_LEVEL);
    BACKOFF_BASE_MS.saturating_mul(1u64 << lvl).min(BACKOFF_MAX_MS)
}

/// Status yang dianggap sukses atau error yang tidak boleh memicu fallback.
pub fn is_retryable(d: &Decision) -> bool {
    !matches!(d.action, Action::RequestScoped)
}

/// Format error gaya OpenAI untuk klien.
pub fn openai_error(status: u16, message: &str) -> serde_json::Value {
    let (ty, code) = match status {
        400 => ("invalid_request_error", "bad_request"),
        401 => ("authentication_error", "invalid_api_key"),
        402 => ("billing_error", "payment_required"),
        403 => ("permission_error", "insufficient_quota"),
        404 => ("invalid_request_error", "model_not_found"),
        429 => ("rate_limit_error", "rate_limit_exceeded"),
        502 => ("server_error", "bad_gateway"),
        503 => ("server_error", "service_unavailable"),
        504 => ("server_error", "gateway_timeout"),
        _ => ("server_error", "internal_server_error"),
    };
    serde_json::json!({"error": {"message": message, "type": ty, "code": code}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_rules_before_status() {
        let d = classify("x", 400, "Error: Rate limit reached for requests");
        assert_eq!(d.action, Action::Backoff);
        let d = classify("x", 401, "bad key");
        assert_eq!(d.action, Action::Cooldown(120_000));
        let d = classify("x", 400, "context length exceeded");
        assert_eq!(d.action, Action::RequestScoped);
        let d = classify("x", 500, "boom");
        assert_eq!(d.action, Action::Cooldown(TRANSIENT_COOLDOWN_MS));
        let d = classify("nvidia", 400, "model degraded");
        assert!(d.model_scoped);
        let d = classify("openai", 400, "model degraded");
        assert_eq!(d.action, Action::RequestScoped);
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff_ms(0), 2000);
        assert_eq!(backoff_ms(1), 4000);
        assert_eq!(backoff_ms(20), BACKOFF_MAX_MS);
    }
}
