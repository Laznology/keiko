//! Peringatan budget: log `warn` dan webhook opsional (`alert_webhook_url`).

use serde_json::json;

use crate::budget::BudgetState;
use crate::state::AppState;

pub fn budget_alert(state: &AppState, b: &BudgetState, last_cost: i64) {
    tracing::warn!(budget = %b.id, scope = %b.scope_type, scope_id = %b.scope_id, spent = b.spent_micros + last_cost, limit = b.limit_micros, "budget melewati ambang peringatan");
    metrics::counter!("keiko_budget_alerts_total", "scope" => b.scope_type.clone()).increment(1);
    let Some(url) = state.rt().settings.alert_webhook_url.clone().filter(|u| !u.is_empty()) else { return };
    let payload = json!({
        "type": "budget.threshold",
        "budget_id": b.id,
        "name": b.name,
        "scope_type": b.scope_type,
        "scope_id": b.scope_id,
        "period": b.period,
        "limit_usd": b.limit_micros as f64 / 1e6,
        "spent_usd": (b.spent_micros + last_cost) as f64 / 1e6,
        "threshold_pct": b.soft_limit_pct,
    });
    let http = state.http.clone();
    tokio::spawn(async move {
        if let Err(e) = http.post(&url).json(&payload).send().await {
            tracing::warn!(error = %e, "webhook budget gagal");
        }
    });
}
