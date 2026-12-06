//! SQL for the auth domain. Queries are runtime-checked (`query_as`), so the project builds
//! without a live database; switch to `query_as!` + `cargo sqlx prepare` for compile-time checks.

use chrono::{DateTime, Utc};
use sqlx::PgExecutor;
use uuid::Uuid;

use super::models::User;

const USER_COLS: &str = "id, email, username, first_name, last_name, password_hash, email_verified, \
    is_active, is_admin, plan, plan_expires_at, free_generations_used, premium_credits, \
    token_version, created_at";

pub async fn find_by_id<'e>(ex: impl PgExecutor<'e>, id: Uuid) -> sqlx::Result<Option<User>> {
    sqlx::query_as::<_, User>(&format!("SELECT {USER_COLS} FROM users WHERE id = $1"))
        .bind(id)
        .fetch_optional(ex)
        .await
}

pub async fn find_by_email<'e>(ex: impl PgExecutor<'e>, email: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as::<_, User>(&format!(
        "SELECT {USER_COLS} FROM users WHERE lower(email) = lower($1)"
    ))
    .bind(email)
    .fetch_optional(ex)
    .await
}

pub async fn find_by_identifier<'e>(
    ex: impl PgExecutor<'e>,
    identifier: &str,
) -> sqlx::Result<Option<User>> {
    sqlx::query_as::<_, User>(&format!(
        "SELECT {USER_COLS} FROM users WHERE lower(email) = lower($1) OR lower(username) = lower($1) LIMIT 1"
    ))
    .bind(identifier)
    .fetch_optional(ex)
    .await
}

pub async fn insert_user<'e>(
    ex: impl PgExecutor<'e>,
    email: &str,
    username: &str,
    first_name: &str,
    last_name: &str,
    password_hash: Option<&str>,
    email_verified: bool,
) -> sqlx::Result<User> {
    sqlx::query_as::<_, User>(&format!(
        "INSERT INTO users (email, username, first_name, last_name, password_hash, email_verified) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING {USER_COLS}"
    ))
    .bind(email)
    .bind(username)
    .bind(first_name)
    .bind(last_name)
    .bind(password_hash)
    .bind(email_verified)
    .fetch_one(ex)
    .await
}

pub async fn username_exists<'e>(ex: impl PgExecutor<'e>, username: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE lower(username) = lower($1))")
        .bind(username)
        .fetch_one(ex)
        .await
}

pub async fn mark_verified<'e>(ex: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET email_verified = TRUE, updated_at = now() WHERE id = $1")
        .bind(user_id)
        .execute(ex)
        .await?;
    Ok(())
}

/// Google proved ownership of the address. If the local account was never verified, anyone could
/// have pre-registered it with their own password: drop that password and bump the token version
/// so the pre-hijack credential and any sessions it created are dead.
pub async fn adopt_unverified_for_google<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE users SET email_verified = TRUE, password_hash = NULL, \
         token_version = token_version + 1, updated_at = now() WHERE id = $1",
    )
    .bind(user_id)
    .execute(ex)
    .await?;
    Ok(())
}

/// Sets a new password and invalidates every existing session (access + refresh).
pub async fn set_password_and_revoke<'e>(
    conn: &mut sqlx::PgConnection,
    user_id: Uuid,
    password_hash: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE users SET password_hash = $2, token_version = token_version + 1, \
         updated_at = now() WHERE id = $1",
    )
    .bind(user_id)
    .bind(password_hash)
    .execute(&mut *conn)
    .await?;
    revoke_all_refresh(&mut *conn, user_id).await
}

pub async fn bump_token_version<'e>(ex: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET token_version = token_version + 1 WHERE id = $1")
        .bind(user_id)
        .execute(ex)
        .await?;
    Ok(())
}

// ---------- e-mail tokens ----------

pub async fn insert_email_token<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    kind: &str,
    token_hash: &str,
    expires_at: DateTime<Utc>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO email_tokens (user_id, kind, token_hash, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(kind)
    .bind(token_hash)
    .bind(expires_at)
    .execute(ex)
    .await?;
    Ok(())
}

pub async fn invalidate_email_tokens<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    kind: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind = $2 AND used_at IS NULL",
    )
    .bind(user_id)
    .bind(kind)
    .execute(ex)
    .await?;
    Ok(())
}

/// Atomically burns a token: two concurrent requests with the same token cannot both succeed.
pub async fn consume_email_token<'e>(
    ex: impl PgExecutor<'e>,
    kind: &str,
    token_hash: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "UPDATE email_tokens SET used_at = now() \
         WHERE token_hash = $1 AND kind = $2 AND used_at IS NULL AND expires_at > now() \
         RETURNING user_id",
    )
    .bind(token_hash)
    .bind(kind)
    .fetch_optional(ex)
    .await
}

// ---------- refresh tokens ----------

pub async fn insert_refresh<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    token_hash: &str,
    expires_at: DateTime<Utc>,
    user_agent: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO refresh_tokens (user_id, token_hash, expires_at, user_agent) VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(token_hash)
    .bind(expires_at)
    .bind(user_agent)
    .execute(ex)
    .await?;
    Ok(())
}

pub enum RefreshOutcome {
    Rotated(Uuid),
    /// The token existed but was already used/revoked: a stolen token is being replayed.
    Reused(Uuid),
    Invalid,
}

pub async fn rotate_refresh(
    conn: &mut sqlx::PgConnection,
    token_hash: &str,
) -> sqlx::Result<RefreshOutcome> {
    let rotated: Option<Uuid> = sqlx::query_scalar(
        "UPDATE refresh_tokens SET revoked_at = now() \
         WHERE token_hash = $1 AND revoked_at IS NULL AND expires_at > now() RETURNING user_id",
    )
    .bind(token_hash)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(uid) = rotated {
        return Ok(RefreshOutcome::Rotated(uid));
    }
    let reused: Option<Uuid> = sqlx::query_scalar(
        // 10 s grace: two tabs refreshing at the same moment must not look like token theft.
        "SELECT user_id FROM refresh_tokens WHERE token_hash = $1 \
         AND revoked_at IS NOT NULL AND revoked_at < now() - interval '10 seconds'",
    )
    .bind(token_hash)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(match reused {
        Some(uid) => RefreshOutcome::Reused(uid),
        None => RefreshOutcome::Invalid,
    })
}

pub async fn revoke_refresh<'e>(ex: impl PgExecutor<'e>, token_hash: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE refresh_tokens SET revoked_at = now() WHERE token_hash = $1 AND revoked_at IS NULL")
        .bind(token_hash)
        .execute(ex)
        .await?;
    Ok(())
}

pub async fn revoke_all_refresh<'e>(ex: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE refresh_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
        .bind(user_id)
        .execute(ex)
        .await?;
    Ok(())
}

// ---------- device fingerprints ----------

/// How many *distinct accounts* have used this device (old rule: max 2 per device).
pub async fn accounts_for_fingerprint<'e>(
    ex: impl PgExecutor<'e>,
    fingerprint: &str,
) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(DISTINCT user_id) FROM device_fingerprints WHERE fingerprint = $1")
        .bind(fingerprint)
        .fetch_one(ex)
        .await
}

/// Returns true if this (user, device) pair is new.
pub async fn record_fingerprint<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    fingerprint: &str,
    ip: &str,
    user_agent: Option<&str>,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "INSERT INTO device_fingerprints (user_id, fingerprint, ip, user_agent) \
         VALUES ($1, $2, $3::inet, $4) ON CONFLICT (user_id, fingerprint) DO NOTHING",
    )
    .bind(user_id)
    .bind(fingerprint)
    .bind(ip)
    .bind(user_agent)
    .execute(ex)
    .await?;
    Ok(res.rows_affected() == 1)
}
