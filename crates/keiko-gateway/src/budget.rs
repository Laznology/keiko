//! Budget pengeluaran per org, tim, proyek, pengguna, virtual key dan model.
//!
//! Setiap budget punya periode (`daily`, `weekly`, `monthly`, `total`), batas
//! dalam mikro-USD, ambang peringatan (soft limit) dan aksi (`block` atau `alert`).
//! Pengecekan dilakukan sebelum request; pengeluaran dicatat secara atomik setelah
//! respons selesai. Karena cek dan catat terpisah, request paralel bisa melewati
//! batas paling banyak sebesar biaya request yang sedang berjalan.

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use keiko_core::pricing::glob_match;

const PERIOD_START_SQL: &str = "CASE b.period WHEN 'daily' THEN date_trunc('day', now(), 'UTC') WHEN 'weekly' THEN date_trunc('week', now(), 'UTC') WHEN 'monthly' THEN date_trunc('month', now(), 'UTC') ELSE 'epoch'::timestamptz END";

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct BudgetState {
    pub id: Uuid,
    pub name: String,
    pub scope_type: String,
    pub scope_id: String,
    pub model_pattern: Option<String>,
    pub period: String,
    pub limit_micros: i64,
    pub soft_limit_pct: i32,
    pub action: String,
    pub spent_micros: i64,
    pub alerted: bool,
}

/// Konteks pemilik request untuk mencari budget yang berlaku.
#[derive(Debug, Clone, Default)]
pub struct BudgetCtx {
    pub org_id: Option<Uuid>,
    pub key_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub team_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Exceeded {
    pub budget_id: Uuid,
    pub name: String,
    pub scope_type: String,
    pub period: String,
    pub limit_micros: i64,
    pub spent_micros: i64,
}

impl Exceeded {
    pub fn message(&self) -> String {
        format!(
            "Budget {} ({} {}) habis: terpakai ${:.4} dari ${:.4}",
            if self.name.is_empty() { self.budget_id.to_string() } else { self.name.clone() },
            self.scope_type,
            self.period,
            self.spent_micros as f64 / 1e6,
            self.limit_micros as f64 / 1e6
        )
    }
}

impl BudgetState {
    /// Apakah budget ini berlaku untuk model (format `provider/model`).
    pub fn applies_to_model(&self, provider: &str, model: &str) -> bool {
        let full = format!("{provider}/{model}");
        let pattern = match self.scope_type.as_str() {
            "model" => Some(self.scope_id.as_str()),
            _ => self.model_pattern.as_deref(),
        };
        match pattern {
            None | Some("") | Some("*") => true,
            Some(p) => glob_match(p, &full) || glob_match(p, model),
        }
    }

    pub fn is_model_specific(&self) -> bool {
        self.scope_type == "model" || self.model_pattern.as_deref().map(|p| !p.is_empty() && p != "*").unwrap_or(false)
    }
}

/// Muat budget yang berlaku untuk konteks beserta pengeluaran periode berjalan.
pub async fn applicable(db: &PgPool, ctx: &BudgetCtx) -> Result<Vec<BudgetState>, sqlx::Error> {
    let s = |u: Option<Uuid>| u.map(|x| x.to_string()).unwrap_or_else(|| "-".into());
    let sql = format!(
        "SELECT b.id, b.name, b.scope_type, b.scope_id, b.model_pattern, b.period, b.limit_micros, b.soft_limit_pct, b.action, COALESCE(s.spent_micros, 0) AS spent_micros, COALESCE(s.alerted, false) AS alerted
         FROM budgets b LEFT JOIN budget_spend s ON s.budget_id = b.id AND s.period_start = {PERIOD_START_SQL}
         WHERE (b.scope_type = 'org' AND b.scope_id = $1) OR (b.scope_type = 'key' AND b.scope_id = $2) OR (b.scope_type = 'user' AND b.scope_id = $3)
            OR (b.scope_type = 'team' AND b.scope_id = $4) OR (b.scope_type = 'project' AND b.scope_id = $5) OR (b.scope_type = 'model' AND ($1 = '-' OR b.org_id::text = $1))"
    );
    sqlx::query_as::<_, BudgetState>(&sql)
        .bind(s(ctx.org_id))
        .bind(s(ctx.key_id))
        .bind(s(ctx.user_id))
        .bind(s(ctx.team_id))
        .bind(s(ctx.project_id))
        .fetch_all(db)
        .await
}

/// Cek budget non-model (dipanggil sebelum routing).
pub fn check_scope(budgets: &[BudgetState]) -> Result<(), Exceeded> {
    for b in budgets.iter().filter(|b| !b.is_model_specific() && b.action == "block") {
        if b.spent_micros >= b.limit_micros {
            return Err(exceeded(b));
        }
    }
    Ok(())
}

/// Cek budget yang spesifik model untuk kandidat tertentu.
pub fn check_model(budgets: &[BudgetState], provider: &str, model: &str) -> Result<(), Exceeded> {
    for b in budgets.iter().filter(|b| b.is_model_specific() && b.action == "block") {
        if b.applies_to_model(provider, model) && b.spent_micros >= b.limit_micros {
            return Err(exceeded(b));
        }
    }
    Ok(())
}

fn exceeded(b: &BudgetState) -> Exceeded {
    Exceeded { budget_id: b.id, name: b.name.clone(), scope_type: b.scope_type.clone(), period: b.period.clone(), limit_micros: b.limit_micros, spent_micros: b.spent_micros }
}

/// Catat pengeluaran secara atomik. Mengembalikan budget yang baru melewati soft limit.
pub async fn record(db: &PgPool, budgets: &[BudgetState], provider: &str, model: &str, cost_micros: i64) -> Result<Vec<BudgetState>, sqlx::Error> {
    let ids: Vec<Uuid> = budgets.iter().filter(|b| b.applies_to_model(provider, model)).map(|b| b.id).collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "INSERT INTO budget_spend (budget_id, period_start, spent_micros, request_count)
         SELECT b.id, {PERIOD_START_SQL}, $2, 1 FROM budgets b WHERE b.id = ANY($1)
         ON CONFLICT (budget_id, period_start) DO UPDATE SET spent_micros = budget_spend.spent_micros + EXCLUDED.spent_micros, request_count = budget_spend.request_count + 1"
    );
    sqlx::query(&sql).bind(&ids).bind(cost_micros).execute(db).await?;
    let crossed: Vec<BudgetState> = budgets
        .iter()
        .filter(|b| ids.contains(&b.id) && !b.alerted)
        .filter(|b| {
            let after = b.spent_micros + cost_micros;
            b.limit_micros > 0 && after * 100 >= b.limit_micros * b.soft_limit_pct as i64
        })
        .cloned()
        .collect();
    if !crossed.is_empty() {
        let cids: Vec<Uuid> = crossed.iter().map(|b| b.id).collect();
        let sql = format!("UPDATE budget_spend s SET alerted = true FROM budgets b WHERE s.budget_id = b.id AND b.id = ANY($1) AND s.period_start = {PERIOD_START_SQL}");
        sqlx::query(&sql).bind(&cids).execute(db).await?;
    }
    Ok(crossed)
}

/// Status semua budget organisasi (untuk dashboard).
pub async fn all_with_spend(db: &PgPool, org: Uuid) -> Result<Vec<BudgetState>, sqlx::Error> {
    let sql = format!(
        "SELECT b.id, b.name, b.scope_type, b.scope_id, b.model_pattern, b.period, b.limit_micros, b.soft_limit_pct, b.action, COALESCE(s.spent_micros, 0) AS spent_micros, COALESCE(s.alerted, false) AS alerted
         FROM budgets b LEFT JOIN budget_spend s ON s.budget_id = b.id AND s.period_start = {PERIOD_START_SQL} WHERE b.org_id = $1 ORDER BY b.created_at"
    );
    sqlx::query_as::<_, BudgetState>(&sql).bind(org).fetch_all(db).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(scope: &str, scope_id: &str, pat: Option<&str>, limit: i64, spent: i64) -> BudgetState {
        BudgetState { id: Uuid::new_v4(), name: String::new(), scope_type: scope.into(), scope_id: scope_id.into(), model_pattern: pat.map(|s| s.into()), period: "monthly".into(), limit_micros: limit, soft_limit_pct: 80, action: "block".into(), spent_micros: spent, alerted: false }
    }

    #[test]
    fn scope_and_model_checks() {
        let list = vec![b("key", "k", None, 100, 50), b("model", "anthropic/claude-*", None, 10, 10), b("team", "t", Some("openai/*"), 5, 9)];
        assert!(check_scope(&list).is_ok());
        assert!(check_model(&list, "anthropic", "claude-sonnet-4").is_err());
        assert!(check_model(&list, "openai", "gpt-4o").is_err());
        assert!(check_model(&list, "groq", "llama").is_ok());
        let list2 = vec![b("key", "k", None, 100, 100)];
        assert!(check_scope(&list2).is_err());
    }
}
