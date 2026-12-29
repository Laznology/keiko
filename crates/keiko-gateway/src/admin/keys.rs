//! Virtual key dan budget.

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::{Admin, ApiError, Role};
use crate::budget;
use crate::state::AppState;

#[derive(Serialize, sqlx::FromRow)]
pub struct KeyRow {
    pub id: Uuid,
    pub name: String,
    pub key_prefix: String,
    pub scope: String,
    pub owner_user_id: Option<Uuid>,
    pub owner_email: Option<String>,
    pub team_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub allowed_models: Vec<String>,
    pub blocked_models: Vec<String>,
    pub allowed_mcp_tools: Vec<String>,
    pub rpm_limit: Option<i32>,
    pub tpm_limit: Option<i32>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub status: String,
    pub metadata: Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_used_at: Option<chrono::DateTime<chrono::Utc>>,
    pub spend_30d_micros: i64,
}

pub async fn list_keys(State(s): State<AppState>, a: Admin) -> Result<Json<Vec<KeyRow>>, ApiError> {
    let only_own = a.role < Role::Admin;
    let rows = sqlx::query_as::<_, KeyRow>(
        "SELECT k.id, k.name, k.key_prefix, k.scope, k.owner_user_id, u.email AS owner_email, k.team_id, k.project_id, k.allowed_models, k.blocked_models, k.allowed_mcp_tools, k.rpm_limit, k.tpm_limit, k.expires_at, k.status, k.metadata, k.created_at, k.last_used_at,
         COALESCE((SELECT sum(cost_micros) FROM request_logs l WHERE l.key_id = k.id AND l.created_at > now() - interval '30 days'), 0)::bigint AS spend_30d_micros
         FROM virtual_keys k LEFT JOIN users u ON u.id = k.owner_user_id
         WHERE k.org_id = $1 AND ($2 = false OR k.owner_user_id = $3 OR k.created_by = $3) ORDER BY k.created_at DESC",
    )
    .bind(a.org_id)
    .bind(only_own)
    .bind(a.user_id)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize, Default)]
pub struct KeyBudget {
    pub limit_usd: f64,
    #[serde(default = "monthly")]
    pub period: String,
}

fn monthly() -> String {
    "monthly".into()
}

const SCOPES: [&str; 4] = ["user", "team", "project", "organization"];

fn check_scope(scope: &str) -> Result<(), ApiError> {
    if SCOPES.contains(&scope) {
        Ok(())
    } else {
        Err(ApiError::bad("scope harus user, team, project atau organization"))
    }
}

/// Scope menentukan pemilik key: user memakai owner_user_id, team memakai team_id,
/// project memakai project_id, organization tidak punya pemilik.
fn scope_fields(scope: &str, owner: Option<Uuid>, team: Option<Uuid>, project: Option<Uuid>, actor: Uuid) -> Result<(Option<Uuid>, Option<Uuid>, Option<Uuid>), ApiError> {
    check_scope(scope)?;
    match scope {
        "user" => Ok((Some(owner.unwrap_or(actor)), None, None)),
        "team" => match team {
            Some(t) => Ok((None, Some(t), None)),
            None => Err(ApiError::bad("key scope team butuh team_id")),
        },
        "project" => match project {
            Some(p) => Ok((None, None, Some(p))),
            None => Err(ApiError::bad("key scope project butuh project_id")),
        },
        _ => Ok((None, None, None)),
    }
}

async fn check_refs(s: &AppState, a: &Admin, scope: &str, owner: Option<Uuid>, team: Option<Uuid>, project: Option<Uuid>) -> Result<(), ApiError> {
    if a.role < Role::Admin {
        match scope {
            "user" if owner == Some(a.user_id) => {}
            "team" => {
                let t = team.ok_or_else(|| ApiError::bad("key scope team butuh team_id"))?;
                let ok: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM team_members WHERE team_id = $1 AND user_id = $2").bind(t).bind(a.user_id).fetch_optional(&s.db).await?;
                if ok.is_none() {
                    return Err(ApiError::forbidden("Anda bukan anggota tim itu"));
                }
            }
            _ => return Err(ApiError::forbidden("key scope ini hanya bisa dibuat admin")),
        }
    }
    if let Some(u) = owner {
        let ok: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM users WHERE id = $1 AND org_id = $2").bind(u).bind(a.org_id).fetch_optional(&s.db).await?;
        if ok.is_none() {
            return Err(ApiError::bad("pengguna tidak ditemukan di organisasi ini"));
        }
    }
    if let Some(t) = team {
        let ok: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM teams WHERE id = $1 AND org_id = $2").bind(t).bind(a.org_id).fetch_optional(&s.db).await?;
        if ok.is_none() {
            return Err(ApiError::bad("tim tidak ditemukan di organisasi ini"));
        }
    }
    if let Some(p) = project {
        let ok: Option<(i32,)> = sqlx::query_as("SELECT 1 FROM projects WHERE id = $1 AND org_id = $2").bind(p).bind(a.org_id).fetch_optional(&s.db).await?;
        if ok.is_none() {
            return Err(ApiError::bad("proyek tidak ditemukan di organisasi ini"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct NewKey {
    pub name: String,
    pub scope: Option<String>,
    pub owner_user_id: Option<Uuid>,
    pub team_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub allowed_models: Vec<String>,
    #[serde(default)]
    pub blocked_models: Vec<String>,
    #[serde(default)]
    pub allowed_mcp_tools: Vec<String>,
    pub rpm_limit: Option<i32>,
    pub tpm_limit: Option<i32>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    pub metadata: Value,
    pub budget: Option<KeyBudget>,
}

pub async fn create_key(State(s): State<AppState>, a: Admin, Json(r): Json<NewKey>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Member)?;
    if a.role < Role::Admin && r.owner_user_id.is_some_and(|o| o != a.user_id) {
        return Err(ApiError::forbidden("Anda hanya bisa membuat key untuk diri sendiri"));
    }
    let scope = match r.scope.as_deref() {
        Some(v) => {
            check_scope(v)?;
            v.to_string()
        }
        None if r.project_id.is_some() => "project".into(),
        None if r.team_id.is_some() => "team".into(),
        None => "user".into(),
    };
    let (owner, team_id, project_id) = scope_fields(&scope, r.owner_user_id, r.team_id, r.project_id, a.user_id)?;
    check_refs(&s, &a, &scope, owner, team_id, project_id).await?;
    let (plain, prefix, hash) = s.crypto.new_virtual_key();
    let id = Uuid::new_v4();
    let meta = if r.metadata.is_null() { json!({}) } else { r.metadata.clone() };
    sqlx::query("INSERT INTO virtual_keys (id, org_id, name, key_prefix, key_hash, scope, owner_user_id, team_id, project_id, allowed_models, blocked_models, allowed_mcp_tools, rpm_limit, tpm_limit, expires_at, metadata, created_by) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)")
        .bind(id)
        .bind(a.org_id)
        .bind(&r.name)
        .bind(&prefix)
        .bind(&hash)
        .bind(&scope)
        .bind(owner)
        .bind(team_id)
        .bind(project_id)
        .bind(&r.allowed_models)
        .bind(&r.blocked_models)
        .bind(&r.allowed_mcp_tools)
        .bind(r.rpm_limit)
        .bind(r.tpm_limit)
        .bind(r.expires_at)
        .bind(meta)
        .bind(a.user_id)
        .execute(&s.db)
        .await?;
    if let Some(b) = &r.budget {
        if a.role < Role::Admin && b.limit_usd <= 0.0 {
            return Err(ApiError::bad("limit budget harus > 0"));
        }
        sqlx::query("INSERT INTO budgets (id, org_id, name, scope_type, scope_id, period, limit_micros) VALUES ($1,$2,$3,'key',$4,$5,$6)")
            .bind(Uuid::new_v4())
            .bind(a.org_id)
            .bind(format!("Budget key {}", r.name))
            .bind(id.to_string())
            .bind(&b.period)
            .bind((b.limit_usd * 1e6).round() as i64)
            .execute(&s.db)
            .await?;
    }
    super::audit(&s, &a, "key.create", &id.to_string(), json!({"name": r.name, "prefix": prefix, "scope": scope})).await;
    Ok(Json(json!({"id": id, "key": plain, "key_prefix": prefix})))
}

/// Bedakan field yang tidak dikirim (`None`) dari `null` eksplisit (`Some(None)`).
pub fn nullable<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
pub struct UpdateKey {
    pub name: Option<String>,
    pub scope: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub owner_user_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "nullable")]
    pub team_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "nullable")]
    pub project_id: Option<Option<Uuid>>,
    pub allowed_models: Option<Vec<String>>,
    pub blocked_models: Option<Vec<String>>,
    pub allowed_mcp_tools: Option<Vec<String>>,
    #[serde(default, deserialize_with = "nullable")]
    pub rpm_limit: Option<Option<i32>>,
    #[serde(default, deserialize_with = "nullable")]
    pub tpm_limit: Option<Option<i32>>,
    #[serde(default, deserialize_with = "nullable")]
    pub expires_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    pub metadata: Option<Value>,
}

async fn owned(s: &AppState, a: &Admin, id: Uuid) -> Result<(), ApiError> {
    let row: Option<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as("SELECT owner_user_id, created_by FROM virtual_keys WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).fetch_optional(&s.db).await?;
    let (owner, created_by) = row.ok_or_else(ApiError::not_found)?;
    if a.role < Role::Admin && owner != Some(a.user_id) && created_by != Some(a.user_id) {
        return Err(ApiError::forbidden("key ini bukan milik Anda"));
    }
    Ok(())
}

pub async fn update_key(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, Json(r): Json<UpdateKey>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Member)?;
    owned(&s, &a, id).await?;
    let cur: Option<(String, Option<Uuid>, Option<Uuid>, Option<Uuid>)> =
        sqlx::query_as("SELECT scope, owner_user_id, team_id, project_id FROM virtual_keys WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).fetch_optional(&s.db).await?;
    let (cur_scope, cur_owner, cur_team, cur_project) = cur.ok_or_else(ApiError::not_found)?;
    let scope = r.scope.clone().unwrap_or_else(|| cur_scope.clone());
    let owner = if a.role < Role::Admin && r.scope.is_none() { cur_owner } else { r.owner_user_id.unwrap_or(cur_owner) };
    if a.role < Role::Admin {
        if scope == "user" || r.scope.is_none() && cur_scope == "user" {
            if owner != Some(a.user_id) {
                return Err(ApiError::forbidden("Anda hanya bisa mengatur pemilik key Anda sendiri"));
            }
        }
    }
    let team = r.team_id.unwrap_or(cur_team);
    let project = r.project_id.unwrap_or(cur_project);
    let (owner, team, project) = scope_fields(&scope, owner, team, project, a.user_id)?;
    check_refs(&s, &a, &scope, owner, team, project).await?;
    let mut tx = s.db.begin().await?;
    if let Some(v) = &r.name {
        sqlx::query("UPDATE virtual_keys SET name = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    sqlx::query("UPDATE virtual_keys SET scope = $2, owner_user_id = $3, team_id = $4, project_id = $5 WHERE id = $1")
        .bind(id)
        .bind(&scope)
        .bind(owner)
        .bind(team)
        .bind(project)
        .execute(&mut *tx)
        .await?;
    if let Some(v) = &r.allowed_models {
        sqlx::query("UPDATE virtual_keys SET allowed_models = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    if let Some(v) = &r.blocked_models {
        sqlx::query("UPDATE virtual_keys SET blocked_models = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    if let Some(v) = &r.allowed_mcp_tools {
        sqlx::query("UPDATE virtual_keys SET allowed_mcp_tools = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    if let Some(v) = r.rpm_limit {
        sqlx::query("UPDATE virtual_keys SET rpm_limit = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    if let Some(v) = r.tpm_limit {
        sqlx::query("UPDATE virtual_keys SET tpm_limit = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    if let Some(v) = r.expires_at {
        sqlx::query("UPDATE virtual_keys SET expires_at = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    if let Some(v) = &r.metadata {
        sqlx::query("UPDATE virtual_keys SET metadata = $2 WHERE id = $1").bind(id).bind(v).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    s.key_cache.clear();
    super::audit(&s, &a, "key.update", &id.to_string(), json!({"scope": scope})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn revoke_key(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Member)?;
    owned(&s, &a, id).await?;
    sqlx::query("UPDATE virtual_keys SET status = 'revoked' WHERE id = $1").bind(id).execute(&s.db).await?;
    s.key_cache.clear();
    super::audit(&s, &a, "key.revoke", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_key(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Member)?;
    owned(&s, &a, id).await?;
    sqlx::query("DELETE FROM virtual_keys WHERE id = $1").bind(id).execute(&s.db).await?;
    sqlx::query("DELETE FROM budgets WHERE scope_type = 'key' AND scope_id = $1").bind(id.to_string()).execute(&s.db).await?;
    s.key_cache.clear();
    super::audit(&s, &a, "key.delete", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn list_budgets(State(s): State<AppState>, a: Admin) -> Result<Json<Vec<budget::BudgetState>>, ApiError> {
    Ok(Json(budget::all_with_spend(&s.db, a.org_id).await?))
}

#[derive(Deserialize)]
pub struct NewBudget {
    #[serde(default)]
    pub name: String,
    pub scope_type: String,
    pub scope_id: String,
    pub model_pattern: Option<String>,
    pub period: String,
    pub limit_usd: f64,
    #[serde(default = "eighty")]
    pub soft_limit_pct: i32,
    #[serde(default = "block")]
    pub action: String,
}

fn eighty() -> i32 {
    80
}
fn block() -> String {
    "block".into()
}

pub async fn create_budget(State(s): State<AppState>, a: Admin, Json(r): Json<NewBudget>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    if r.limit_usd < 0.0 {
        return Err(ApiError::bad("limit tidak boleh negatif"));
    }
    let scope_id = if r.scope_type == "org" { a.org_id.to_string() } else { r.scope_id.clone() };
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO budgets (id, org_id, name, scope_type, scope_id, model_pattern, period, limit_micros, soft_limit_pct, action) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
        .bind(id)
        .bind(a.org_id)
        .bind(&r.name)
        .bind(&r.scope_type)
        .bind(scope_id)
        .bind(r.model_pattern.filter(|p| !p.is_empty()))
        .bind(&r.period)
        .bind((r.limit_usd * 1e6).round() as i64)
        .bind(r.soft_limit_pct)
        .bind(&r.action)
        .execute(&s.db)
        .await?;
    super::audit(&s, &a, "budget.create", &id.to_string(), json!({"scope": r.scope_type, "limit_usd": r.limit_usd})).await;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
pub struct UpdateBudget {
    pub name: Option<String>,
    pub limit_usd: Option<f64>,
    pub soft_limit_pct: Option<i32>,
    pub action: Option<String>,
    pub period: Option<String>,
}

pub async fn update_budget(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, Json(r): Json<UpdateBudget>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("UPDATE budgets SET name = COALESCE($3, name), limit_micros = COALESCE($4, limit_micros), soft_limit_pct = COALESCE($5, soft_limit_pct), action = COALESCE($6, action), period = COALESCE($7, period) WHERE id = $1 AND org_id = $2")
        .bind(id)
        .bind(a.org_id)
        .bind(&r.name)
        .bind(r.limit_usd.map(|v| (v * 1e6).round() as i64))
        .bind(r.soft_limit_pct)
        .bind(&r.action)
        .bind(&r.period)
        .execute(&s.db)
        .await?;
    super::audit(&s, &a, "budget.update", &id.to_string(), json!({"limit_usd": r.limit_usd})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_budget(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM budgets WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).execute(&s.db).await?;
    super::audit(&s, &a, "budget.delete", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn reset_budget(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM budget_spend WHERE budget_id = (SELECT id FROM budgets WHERE id = $1 AND org_id = $2)").bind(id).bind(a.org_id).execute(&s.db).await?;
    super::audit(&s, &a, "budget.reset", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}
