//! Read-only admin endpoints, all paginated (the Django admin views returned unbounded lists).

use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{error::AppResult, middleware::auth::AdminUser, state::AppState};

#[derive(Deserialize)]
struct PageQ {
    limit: Option<i64>,
    offset: Option<i64>,
}
impl PageQ {
    fn clamp(&self) -> (i64, i64) {
        (self.limit.unwrap_or(50).clamp(1, 200), self.offset.unwrap_or(0).max(0))
    }
}

#[derive(Serialize, sqlx::FromRow)]
struct AdminUserRow {
    id: Uuid,
    email: String,
    username: String,
    plan: String,
    plan_expires_at: Option<DateTime<Utc>>,
    email_verified: bool,
    is_active: bool,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
struct AuditRow {
    id: i64,
    user_id: Option<Uuid>,
    kind: String,
    detail: Value,
    created_at: DateTime<Utc>,
}

async fn users(State(st): State<AppState>, _a: AdminUser, Query(q): Query<PageQ>) -> AppResult<Json<Vec<AdminUserRow>>> {
    let (limit, offset) = q.clamp();
    let rows = sqlx::query_as(
        "SELECT id, email, username, plan, plan_expires_at, email_verified, is_active, created_at \
         FROM users ORDER BY created_at DESC LIMIT $1 OFFSET $2",
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

async fn audit(State(st): State<AppState>, _a: AdminUser, Query(q): Query<PageQ>) -> AppResult<Json<Vec<AuditRow>>> {
    let (limit, offset) = q.clamp();
    let rows = sqlx::query_as(
        "SELECT id, user_id, kind, detail, created_at FROM audit_events ORDER BY created_at DESC LIMIT $1 OFFSET $2",
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/users", get(users)).route("/audit", get(audit))
}
