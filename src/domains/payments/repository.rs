use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use super::models::{Transaction, TransactionDto};

const COLS: &str = "id, user_id, reference, product, amount_kobo, currency, status, \
    authorization_url, access_code, created_at";

pub async fn insert_pending<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    reference: &str,
    product: &str,
    amount_kobo: i64,
    authorization_url: &str,
    access_code: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO transactions (user_id, reference, product, amount_kobo, authorization_url, access_code) \
         VALUES ($1,$2,$3,$4,$5,$6)",
    )
    .bind(user_id)
    .bind(reference)
    .bind(product)
    .bind(amount_kobo)
    .bind(authorization_url)
    .bind(access_code)
    .execute(ex)
    .await?;
    Ok(())
}

/// A still-fresh pending checkout for the same product, so a double click reuses the same
/// checkout page instead of creating a second charge attempt.
pub async fn recent_pending<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    product: &str,
) -> sqlx::Result<Option<Transaction>> {
    sqlx::query_as::<_, Transaction>(&format!(
        "SELECT {COLS} FROM transactions WHERE user_id = $1 AND product = $2 AND status = 'pending' \
         AND authorization_url IS NOT NULL AND created_at > now() - interval '10 minutes' \
         ORDER BY created_at DESC LIMIT 1"
    ))
    .bind(user_id)
    .bind(product)
    .fetch_optional(ex)
    .await
}

pub async fn find_by_reference<'e>(ex: impl PgExecutor<'e>, reference: &str) -> sqlx::Result<Option<Transaction>> {
    sqlx::query_as::<_, Transaction>(&format!("SELECT {COLS} FROM transactions WHERE reference = $1"))
        .bind(reference)
        .fetch_optional(ex)
        .await
}

/// Row lock: concurrent deliveries of the same webhook (Bachs retries, plus our verify
/// endpoint) serialise here, and only the first one sees `pending`.
pub async fn lock_by_reference(conn: &mut PgConnection, reference: &str) -> sqlx::Result<Option<Transaction>> {
    sqlx::query_as::<_, Transaction>(&format!(
        "SELECT {COLS} FROM transactions WHERE reference = $1 FOR UPDATE"
    ))
    .bind(reference)
    .fetch_optional(&mut *conn)
    .await
}

pub async fn set_status<'e>(
    ex: impl PgExecutor<'e>,
    id: Uuid,
    status: &str,
    reason: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE transactions SET status = $2, failure_reason = $3, completed_at = now() WHERE id = $1")
        .bind(id)
        .bind(status)
        .bind(reason)
        .execute(ex)
        .await?;
    Ok(())
}

/// Extend from whichever is later: now, or the current expiry (paying early does not waste days).
pub async fn grant_subscription(
    conn: &mut PgConnection,
    user_id: Uuid,
    plan: &str,
    days: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE users SET plan = $2, \
         plan_expires_at = GREATEST(COALESCE(plan_expires_at, now()), now()) + make_interval(days => $3), \
         updated_at = now() WHERE id = $1",
    )
    .bind(user_id)
    .bind(plan)
    .bind(days as i32)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn grant_credit(conn: &mut PgConnection, user_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET premium_credits = premium_credits + 1, updated_at = now() WHERE id = $1")
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn audit<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Option<Uuid>,
    kind: &str,
    detail: serde_json::Value,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO audit_events (user_id, kind, detail) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(kind)
        .bind(detail)
        .execute(ex)
        .await?;
    Ok(())
}

pub async fn list_for_user<'e>(ex: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<Vec<TransactionDto>> {
    sqlx::query_as(
        "SELECT reference, product, amount_kobo, currency, status, created_at FROM transactions \
         WHERE user_id = $1 ORDER BY created_at DESC LIMIT 100",
    )
    .bind(user_id)
    .fetch_all(ex)
    .await
}

/// The success redirect carries Bachs' `checkout_id`; the app's own reference also works.
pub async fn find_by_reference_or_checkout<'e>(
    ex: impl PgExecutor<'e>,
    key: &str,
) -> sqlx::Result<Option<Transaction>> {
    sqlx::query_as::<_, Transaction>(&format!(
        "SELECT {COLS} FROM transactions WHERE reference = $1 OR access_code = $1 LIMIT 1"
    ))
    .bind(key)
    .fetch_optional(ex)
    .await
}
