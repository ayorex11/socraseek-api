//! Read-only admin endpoints. Lists are paginated (the Django admin views returned unbounded lists);
//! `/stats` returns aggregate numbers only, computed in SQL, for the admin dashboard.

use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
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

// ---------------------------------------------------------------------------------------------
// Dashboard stats
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct StatsQ {
    days: Option<i32>,
}

#[derive(Serialize, sqlx::FromRow)]
struct UserStats {
    total: i64,
    verified: i64,
    new_24h: i64,
    new_7d: i64,
    new_30d: i64,
    paying_now: i64,
    student_now: i64,
    premium_now: i64,
    with_credits: i64,
    google_only: i64,
}

#[derive(Serialize, sqlx::FromRow)]
struct DocStats {
    total: i64,
    completed: i64,
    failed: i64,
    in_progress: i64,
    new_24h: i64,
    new_7d: i64,
    deep: i64,
    shared: i64,
    cards: i64,
    creators: i64,
}

#[derive(Serialize, sqlx::FromRow)]
struct TimingStats {
    avg_ms: f64,
    median_ms: f64,
    p95_ms: f64,
}

#[derive(Serialize, sqlx::FromRow)]
struct UsageStats {
    studiers_7d: i64,
    card_reviews: i64,
    tests_total: i64,
    tests_7d: i64,
    ai_gradings_total: i64,
    ai_gradings_24h: i64,
    ai_gradings_7d: i64,
    active_24h: i64,
    active_7d: i64,
}

#[derive(Serialize, sqlx::FromRow)]
struct MoneyStats {
    succeeded: i64,
    pending: i64,
    failed: i64,
    revenue_kobo: i64,
    revenue_30d_kobo: i64,
}

#[derive(Serialize, sqlx::FromRow)]
struct DayRow {
    day: NaiveDate,
    signups: i64,
    documents: i64,
    failed: i64,
    active: i64,
    gradings: i64,
    revenue_kobo: i64,
}

#[derive(Serialize, sqlx::FromRow)]
struct RecentSignup {
    id: Uuid,
    email: String,
    username: String,
    plan: String,
    email_verified: bool,
    google_only: bool,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
struct RecentDoc {
    id: Uuid,
    title: String,
    email: String,
    status: String,
    deep: bool,
    card_count: i32,
    processing_ms: Option<i64>,
    attempts: i32,
    error_message: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
struct RecentPayment {
    reference: String,
    email: String,
    product: String,
    amount_kobo: i64,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, sqlx::FromRow)]
struct FailureReason {
    message: String,
    count: i64,
}

#[derive(Serialize)]
struct Stats {
    generated_at: DateTime<Utc>,
    days: i32,
    users: UserStats,
    documents: DocStats,
    timing_30d: TimingStats,
    usage: UsageStats,
    payments: MoneyStats,
    series: Vec<DayRow>,
    recent_signups: Vec<RecentSignup>,
    recent_documents: Vec<RecentDoc>,
    recent_failures: Vec<RecentDoc>,
    failure_reasons_7d: Vec<FailureReason>,
    recent_payments: Vec<RecentPayment>,
}

const USER_STATS: &str = "SELECT count(*) AS total, \
    count(*) FILTER (WHERE email_verified) AS verified, \
    count(*) FILTER (WHERE created_at > now() - interval '24 hours') AS new_24h, \
    count(*) FILTER (WHERE created_at > now() - interval '7 days') AS new_7d, \
    count(*) FILTER (WHERE created_at > now() - interval '30 days') AS new_30d, \
    count(*) FILTER (WHERE plan <> 'free' AND plan_expires_at > now()) AS paying_now, \
    count(*) FILTER (WHERE plan = 'student' AND plan_expires_at > now()) AS student_now, \
    count(*) FILTER (WHERE plan = 'premium' AND plan_expires_at > now()) AS premium_now, \
    count(*) FILTER (WHERE premium_credits > 0) AS with_credits, \
    count(*) FILTER (WHERE password_hash IS NULL) AS google_only \
    FROM users";

const DOC_STATS: &str = "SELECT count(*) AS total, \
    count(*) FILTER (WHERE status = 'completed') AS completed, \
    count(*) FILTER (WHERE status = 'failed') AS failed, \
    count(*) FILTER (WHERE status IN ('queued', 'processing')) AS in_progress, \
    count(*) FILTER (WHERE created_at > now() - interval '24 hours') AS new_24h, \
    count(*) FILTER (WHERE created_at > now() - interval '7 days') AS new_7d, \
    count(*) FILTER (WHERE is_premium_generation) AS deep, \
    count(*) FILTER (WHERE is_public AND status = 'completed' AND deleted_at IS NULL) AS shared, \
    coalesce(sum(card_count) FILTER (WHERE status = 'completed'), 0)::bigint AS cards, \
    count(DISTINCT user_id) AS creators \
    FROM documents";

const TIMING: &str = "SELECT coalesce(avg(processing_ms), 0)::float8 AS avg_ms, \
    coalesce(percentile_cont(0.5) WITHIN GROUP (ORDER BY processing_ms), 0)::float8 AS median_ms, \
    coalesce(percentile_cont(0.95) WITHIN GROUP (ORDER BY processing_ms), 0)::float8 AS p95_ms \
    FROM documents WHERE status = 'completed' AND processing_ms IS NOT NULL \
    AND completed_at > now() - interval '30 days'";

const USAGE: &str = "SELECT \
    (SELECT count(DISTINCT user_id) FROM card_progress WHERE last_seen_at > now() - interval '7 days') AS studiers_7d, \
    (SELECT coalesce(sum(seen_count), 0)::bigint FROM card_progress) AS card_reviews, \
    (SELECT count(*) FROM test_attempts) AS tests_total, \
    (SELECT count(*) FROM test_attempts WHERE created_at > now() - interval '7 days') AS tests_7d, \
    (SELECT count(*) FROM ai_gradings) AS ai_gradings_total, \
    (SELECT count(*) FROM ai_gradings WHERE created_at > now() - interval '24 hours') AS ai_gradings_24h, \
    (SELECT count(*) FROM ai_gradings WHERE created_at > now() - interval '7 days') AS ai_gradings_7d, \
    (SELECT count(DISTINCT user_id) FROM refresh_tokens WHERE created_at > now() - interval '24 hours') AS active_24h, \
    (SELECT count(DISTINCT user_id) FROM refresh_tokens WHERE created_at > now() - interval '7 days') AS active_7d";

const MONEY: &str = "SELECT count(*) FILTER (WHERE status = 'succeeded') AS succeeded, \
    count(*) FILTER (WHERE status = 'pending') AS pending, \
    count(*) FILTER (WHERE status IN ('failed', 'rejected')) AS failed, \
    coalesce(sum(amount_kobo) FILTER (WHERE status = 'succeeded'), 0)::bigint AS revenue_kobo, \
    coalesce(sum(amount_kobo) FILTER (WHERE status = 'succeeded' AND completed_at > now() - interval '30 days'), 0)::bigint AS revenue_30d_kobo \
    FROM transactions WHERE currency = 'NGN'";

const SERIES: &str = "SELECT d::date AS day, \
    (SELECT count(*) FROM users WHERE created_at >= d AND created_at < d + interval '1 day') AS signups, \
    (SELECT count(*) FROM documents WHERE created_at >= d AND created_at < d + interval '1 day') AS documents, \
    (SELECT count(*) FROM documents WHERE status = 'failed' AND created_at >= d AND created_at < d + interval '1 day') AS failed, \
    (SELECT count(DISTINCT user_id) FROM refresh_tokens WHERE created_at >= d AND created_at < d + interval '1 day') AS active, \
    (SELECT count(*) FROM ai_gradings WHERE created_at >= d AND created_at < d + interval '1 day') AS gradings, \
    (SELECT coalesce(sum(amount_kobo), 0)::bigint FROM transactions WHERE status = 'succeeded' AND currency = 'NGN' \
        AND completed_at >= d AND completed_at < d + interval '1 day') AS revenue_kobo \
    FROM generate_series(date_trunc('day', now()) - (($1::int - 1) * interval '1 day'), date_trunc('day', now()), interval '1 day') AS d \
    ORDER BY d";

const RECENT_DOCS: &str = "SELECT d.id, d.title, u.email, d.status, d.is_premium_generation AS deep, d.card_count, \
    d.processing_ms, d.attempts, d.error_message, d.created_at \
    FROM documents d JOIN users u ON u.id = d.user_id";

async fn stats(State(st): State<AppState>, _a: AdminUser, Query(q): Query<StatsQ>) -> AppResult<Json<Stats>> {
    let days = q.days.unwrap_or(30).clamp(7, 90);
    let db = &st.db;
    let users = sqlx::query_as(USER_STATS).fetch_one(db).await?;
    let documents = sqlx::query_as(DOC_STATS).fetch_one(db).await?;
    let timing_30d = sqlx::query_as(TIMING).fetch_one(db).await?;
    let usage = sqlx::query_as(USAGE).fetch_one(db).await?;
    let payments = sqlx::query_as(MONEY).fetch_one(db).await?;
    let series = sqlx::query_as(SERIES).bind(days).fetch_all(db).await?;
    let recent_signups = sqlx::query_as(
        "SELECT id, email, username, plan, email_verified, (password_hash IS NULL) AS google_only, created_at \
         FROM users ORDER BY created_at DESC LIMIT 10",
    )
    .fetch_all(db)
    .await?;
    let recent_documents = sqlx::query_as(&format!("{RECENT_DOCS} ORDER BY d.created_at DESC LIMIT 10"))
        .fetch_all(db)
        .await?;
    let recent_failures = sqlx::query_as(&format!("{RECENT_DOCS} WHERE d.status = 'failed' ORDER BY d.created_at DESC LIMIT 10"))
        .fetch_all(db)
        .await?;
    let failure_reasons_7d = sqlx::query_as(
        "SELECT left(coalesce(nullif(error_message, ''), '(no message)'), 160) AS message, count(*) AS count \
         FROM documents WHERE status = 'failed' AND created_at > now() - interval '7 days' \
         GROUP BY 1 ORDER BY 2 DESC LIMIT 5",
    )
    .fetch_all(db)
    .await?;
    let recent_payments = sqlx::query_as(
        "SELECT t.reference, u.email, t.product, t.amount_kobo, t.status, t.created_at \
         FROM transactions t JOIN users u ON u.id = t.user_id ORDER BY t.created_at DESC LIMIT 10",
    )
    .fetch_all(db)
    .await?;
    Ok(Json(Stats {
        generated_at: Utc::now(),
        days,
        users,
        documents,
        timing_30d,
        usage,
        payments,
        series,
        recent_signups,
        recent_documents,
        recent_failures,
        failure_reasons_7d,
        recent_payments,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/users", get(users)).route("/audit", get(audit)).route("/stats", get(stats))
}