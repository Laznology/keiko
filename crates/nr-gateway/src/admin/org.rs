//! Manajemen pengguna, tim, anggota tim dan proyek.

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::{Admin, ApiError, Role};
use crate::crypto::{hash_password_blocking, random_token};
use crate::login_guard;
use crate::state::AppState;

#[derive(Serialize, sqlx::FromRow)]
pub struct UserRow {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub role: String,
    pub status: String,
    pub auth_provider: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_login_at: Option<chrono::DateTime<chrono::Utc>>,
    pub locked_until: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn list_users(State(s): State<AppState>, a: Admin) -> Result<Json<Vec<UserRow>>, ApiError> {
    a.require(Role::Viewer)?;
    let rows = sqlx::query_as::<_, UserRow>("SELECT u.id, u.email, u.name, u.role, u.status, u.auth_provider, u.created_at, u.last_login_at, t.locked_until FROM users u LEFT JOIN login_throttle t ON t.key = 'email:' || u.email AND t.locked_until > now() WHERE u.org_id = $1 ORDER BY u.created_at").bind(a.org_id).fetch_all(&s.db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct NewUser {
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "member")]
    pub role: String,
    pub password: Option<String>,
}

fn member() -> String {
    "member".into()
}

fn check_role_grant(a: &Admin, role: &str) -> Result<Role, ApiError> {
    let r = Role::parse(role);
    if r.as_str() != role {
        return Err(ApiError::bad("role harus owner, admin, member atau viewer"));
    }
    if r > a.role || (r == Role::Owner && a.role != Role::Owner) {
        return Err(ApiError::forbidden("tidak bisa memberi peran lebih tinggi dari peran Anda"));
    }
    Ok(r)
}

pub async fn create_user(State(s): State<AppState>, a: Admin, Json(r): Json<NewUser>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let role = check_role_grant(&a, &r.role)?;
    if !r.email.contains('@') {
        return Err(ApiError::bad("email tidak valid"));
    }
    if let Some(p) = &r.password {
        login_guard::check_policy(&s.rt().settings, r.email.trim(), p)?;
    }
    let temp = r.password.clone().unwrap_or_else(|| random_token(8));
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, org_id, email, name, password_hash, role, must_change_password) VALUES ($1,$2,$3,$4,$5,$6,true)")
        .bind(id)
        .bind(a.org_id)
        .bind(r.email.trim().to_lowercase())
        .bind(&r.name)
        .bind(hash_password_blocking(&temp).await)
        .bind(role.as_str())
        .execute(&s.db)
        .await?;
    super::audit(&s, &a, "user.create", &id.to_string(), json!({"email": r.email, "role": role.as_str()})).await;
    Ok(Json(json!({"id": id, "temporary_password": if r.password.is_none() { Some(temp) } else { None }})))
}

#[derive(Deserialize)]
pub struct UpdateUser {
    pub name: Option<String>,
    pub role: Option<String>,
    pub status: Option<String>,
}

pub async fn update_user(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, Json(r): Json<UpdateUser>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let (cur_role,): (String,) = sqlx::query_as("SELECT role FROM users WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).fetch_optional(&s.db).await?.ok_or_else(ApiError::not_found)?;
    if Role::parse(&cur_role) > a.role {
        return Err(ApiError::forbidden("tidak bisa mengubah pengguna dengan peran lebih tinggi"));
    }
    if let Some(role) = &r.role {
        check_role_grant(&a, role)?;
        if cur_role == "owner" && role != "owner" {
            let (owners,): (i64,) = sqlx::query_as("SELECT count(*) FROM users WHERE org_id = $1 AND role = 'owner' AND status = 'active'").bind(a.org_id).fetch_one(&s.db).await?;
            if owners <= 1 {
                return Err(ApiError::bad("organisasi harus punya minimal satu owner aktif"));
            }
        }
    }
    if r.status.as_deref() == Some("disabled") && id == a.user_id {
        return Err(ApiError::bad("tidak bisa menonaktifkan akun sendiri"));
    }
    sqlx::query("UPDATE users SET name = COALESCE($2, name), role = COALESCE($3, role), status = COALESCE($4, status) WHERE id = $1")
        .bind(id)
        .bind(&r.name)
        .bind(&r.role)
        .bind(&r.status)
        .execute(&s.db)
        .await?;
    super::audit(&s, &a, "user.update", &id.to_string(), json!({"role": r.role, "status": r.status})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_user(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    if id == a.user_id {
        return Err(ApiError::bad("tidak bisa menghapus akun sendiri"));
    }
    let (role,): (String,) = sqlx::query_as("SELECT role FROM users WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).fetch_optional(&s.db).await?.ok_or_else(ApiError::not_found)?;
    if Role::parse(&role) > a.role {
        return Err(ApiError::forbidden("tidak bisa menghapus pengguna dengan peran lebih tinggi"));
    }
    sqlx::query("DELETE FROM users WHERE id = $1").bind(id).execute(&s.db).await?;
    super::audit(&s, &a, "user.delete", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn reset_password(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let email = manageable(&s, &a, id).await?;
    let temp = random_token(8);
    sqlx::query("UPDATE users SET password_hash = $2, must_change_password = true WHERE id = $1").bind(id).bind(hash_password_blocking(&temp).await).execute(&s.db).await?;
    login_guard::clear(&s.db, &login_guard::email_key(&email)).await?;
    super::audit(&s, &a, "user.reset_password", &id.to_string(), json!({"email": email})).await;
    Ok(Json(json!({"temporary_password": temp})))
}

/// Email pengguna bila `a` boleh mengelolanya: satu organisasi dan peran tidak lebih tinggi.
async fn manageable(s: &AppState, a: &Admin, id: Uuid) -> Result<String, ApiError> {
    let (email, role): (String, String) = sqlx::query_as("SELECT email, role FROM users WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).fetch_optional(&s.db).await?.ok_or_else(ApiError::not_found)?;
    if Role::parse(&role) > a.role {
        return Err(ApiError::forbidden("tidak bisa mengubah pengguna dengan peran lebih tinggi"));
    }
    Ok(email)
}

/// Buka akun yang terkunci karena terlalu banyak gagal login.
pub async fn unlock_user(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let email = manageable(&s, &a, id).await?;
    login_guard::clear(&s.db, &login_guard::email_key(&email)).await?;
    super::audit(&s, &a, "user.unlock", &id.to_string(), json!({"email": email})).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct TeamRow {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub member_count: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub async fn list_teams(State(s): State<AppState>, a: Admin) -> Result<Json<Vec<TeamRow>>, ApiError> {
    let rows = sqlx::query_as::<_, TeamRow>("SELECT t.id, t.name, t.description, (SELECT count(*) FROM team_members m WHERE m.team_id = t.id) AS member_count, t.created_at FROM teams t WHERE t.org_id = $1 ORDER BY t.name").bind(a.org_id).fetch_all(&s.db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct NewTeam {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

pub async fn create_team(State(s): State<AppState>, a: Admin, Json(r): Json<NewTeam>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO teams (id, org_id, name, description) VALUES ($1,$2,$3,$4)").bind(id).bind(a.org_id).bind(r.name.trim()).bind(&r.description).execute(&s.db).await?;
    super::audit(&s, &a, "team.create", &id.to_string(), json!({"name": r.name})).await;
    Ok(Json(json!({"id": id})))
}

pub async fn update_team(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, Json(r): Json<NewTeam>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("UPDATE teams SET name = $3, description = $4 WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).bind(&r.name).bind(&r.description).execute(&s.db).await?;
    super::audit(&s, &a, "team.update", &id.to_string(), json!({"name": r.name})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_team(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM teams WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).execute(&s.db).await?;
    super::audit(&s, &a, "team.delete", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct MemberRow {
    pub user_id: Uuid,
    pub email: String,
    pub name: String,
    pub role: String,
}

pub async fn list_members(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Vec<MemberRow>>, ApiError> {
    let rows = sqlx::query_as::<_, MemberRow>("SELECT u.id AS user_id, u.email, u.name, m.role FROM team_members m JOIN users u ON u.id = m.user_id JOIN teams t ON t.id = m.team_id WHERE m.team_id = $1 AND t.org_id = $2 ORDER BY u.email").bind(id).bind(a.org_id).fetch_all(&s.db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct AddMember {
    pub user_id: Uuid,
    #[serde(default = "member")]
    pub role: String,
}

pub async fn add_member(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>, Json(r): Json<AddMember>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let role = if r.role == "lead" { "lead" } else { "member" };
    sqlx::query("INSERT INTO team_members (team_id, user_id, role) SELECT $1, $2, $3 WHERE EXISTS (SELECT 1 FROM teams WHERE id = $1 AND org_id = $4) ON CONFLICT (team_id, user_id) DO UPDATE SET role = EXCLUDED.role")
        .bind(id)
        .bind(r.user_id)
        .bind(role)
        .bind(a.org_id)
        .execute(&s.db)
        .await?;
    super::audit(&s, &a, "team.member_add", &id.to_string(), json!({"user_id": r.user_id, "role": role})).await;
    Ok(Json(json!({"ok": true})))
}

pub async fn remove_member(State(s): State<AppState>, a: Admin, Path((id, uid)): Path<(Uuid, Uuid)>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM team_members WHERE team_id = $1 AND user_id = $2").bind(id).bind(uid).execute(&s.db).await?;
    super::audit(&s, &a, "team.member_remove", &id.to_string(), json!({"user_id": uid})).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct ProjectRow {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub team_id: Option<Uuid>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub async fn list_projects(State(s): State<AppState>, a: Admin) -> Result<Json<Vec<ProjectRow>>, ApiError> {
    let rows = sqlx::query_as::<_, ProjectRow>("SELECT id, name, description, team_id, created_at FROM projects WHERE org_id = $1 ORDER BY name").bind(a.org_id).fetch_all(&s.db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct NewProject {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub team_id: Option<Uuid>,
}

pub async fn create_project(State(s): State<AppState>, a: Admin, Json(r): Json<NewProject>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO projects (id, org_id, team_id, name, description) VALUES ($1,$2,$3,$4,$5)").bind(id).bind(a.org_id).bind(r.team_id).bind(r.name.trim()).bind(&r.description).execute(&s.db).await?;
    super::audit(&s, &a, "project.create", &id.to_string(), json!({"name": r.name})).await;
    Ok(Json(json!({"id": id})))
}

pub async fn delete_project(State(s): State<AppState>, a: Admin, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    a.require(Role::Admin)?;
    sqlx::query("DELETE FROM projects WHERE id = $1 AND org_id = $2").bind(id).bind(a.org_id).execute(&s.db).await?;
    super::audit(&s, &a, "project.delete", &id.to_string(), json!({})).await;
    Ok(Json(json!({"ok": true})))
}
