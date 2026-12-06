use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::models::{Document, TopicCount, DOC_COLS};

pub struct NewDocument<'a> {
    pub user_id: Uuid,
    pub title: &'a str,
    pub original_filename: &'a str,
    pub upload_key: &'a str,
    pub study_kind: &'a str,
    pub past_questions_key: Option<&'a str>,
    pub past_questions_kind: Option<&'a str>,
    pub is_premium_generation: bool,
    pub charge_source: &'a str,
}

pub async fn insert<'e>(ex: impl PgExecutor<'e>, d: &NewDocument<'_>) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO documents (user_id, title, original_filename, upload_key, study_kind, \
         past_questions_key, past_questions_kind, is_premium_generation, charge_source) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
    )
    .bind(d.user_id)
    .bind(d.title)
    .bind(d.original_filename)
    .bind(d.upload_key)
    .bind(d.study_kind)
    .bind(d.past_questions_key)
    .bind(d.past_questions_kind)
    .bind(d.is_premium_generation)
    .bind(d.charge_source)
    .fetch_one(ex)
    .await
}

pub async fn find<'e>(ex: impl PgExecutor<'e>, id: Uuid) -> sqlx::Result<Option<Document>> {
    sqlx::query_as::<_, Document>(&format!(
        "SELECT {DOC_COLS} FROM documents d WHERE d.id = $1 AND d.deleted_at IS NULL"
    ))
    .bind(id)
    .fetch_optional(ex)
    .await
}

pub async fn list_for_user<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    before: Option<DateTime<Utc>>,
    limit: i64,
) -> sqlx::Result<Vec<Document>> {
    sqlx::query_as::<_, Document>(&format!(
        "SELECT {DOC_COLS} FROM documents d \
         WHERE d.user_id = $1 AND d.deleted_at IS NULL AND ($2::timestamptz IS NULL OR d.created_at < $2) \
         ORDER BY d.created_at DESC LIMIT $3"
    ))
    .bind(user_id)
    .bind(before)
    .bind(limit)
    .fetch_all(ex)
    .await
}

pub async fn set_visibility<'e>(
    ex: impl PgExecutor<'e>,
    id: Uuid,
    user_id: Uuid,
    is_public: bool,
) -> sqlx::Result<bool> {
    let r = sqlx::query(
        "UPDATE documents SET is_public = $3, updated_at = now() \
         WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL",
    )
    .bind(id)
    .bind(user_id)
    .bind(is_public)
    .execute(ex)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Soft delete + unpublish. Returns the raw-upload keys (only present while a job is still
/// pending) so the caller can purge them. Cards stay until the row is hard-deleted.
pub async fn soft_delete(
    pool: &PgPool,
    id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<(Option<String>, Option<String>)>> {
    let mut tx = pool.begin().await?;
    let keys: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT upload_key, past_questions_key FROM documents \
         WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if keys.is_some() {
        sqlx::query(
            "UPDATE documents SET deleted_at = now(), is_public = FALSE, upload_key = NULL, \
             past_questions_key = NULL, updated_at = now() WHERE id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(keys)
}

/// Topic outline of a finished set, in the order the topics first appear.
pub async fn topics<'e>(ex: impl PgExecutor<'e>, doc_id: Uuid) -> sqlx::Result<Vec<TopicCount>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT topic, COUNT(*) FROM cards WHERE document_id = $1 \
         GROUP BY topic ORDER BY MIN(position)",
    )
    .bind(doc_id)
    .fetch_all(ex)
    .await?;
    Ok(rows.into_iter().map(|(topic, cards)| TopicCount { topic, cards }).collect())
}

// ---------------------------------------------------------------- worker side

#[derive(Debug, sqlx::FromRow)]
pub struct JobDoc {
    pub id: Uuid,
    pub user_id: Uuid,
    pub title: String,
    pub upload_key: Option<String>,
    pub study_kind: String,
    pub past_questions_key: Option<String>,
    pub past_questions_kind: Option<String>,
    pub is_premium_generation: bool,
    pub attempts: i32,
}

/// Claim a document for processing. Idempotent by design: a retry (or a re-enqueue by the reaper)
/// can claim a row that is already `processing`, but never one that is finished or deleted, so a
/// duplicate delivery of the same job cannot generate a second quiz or charge twice.
pub async fn claim<'e>(ex: impl PgExecutor<'e>, id: Uuid) -> sqlx::Result<Option<JobDoc>> {
    sqlx::query_as::<_, JobDoc>(
        "UPDATE documents SET status = 'processing', attempts = attempts + 1, updated_at = now() \
         WHERE id = $1 AND status IN ('queued', 'processing') AND deleted_at IS NULL \
         RETURNING id, user_id, title, upload_key, study_kind, past_questions_key, \
                   past_questions_kind, is_premium_generation, attempts",
    )
    .bind(id)
    .fetch_optional(ex)
    .await
}

pub async fn set_stage<'e>(
    ex: impl PgExecutor<'e>,
    id: Uuid,
    stage: &str,
    progress: i16,
    message: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE documents SET stage = $2, progress = $3, stage_message = $4, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(stage)
    .bind(progress)
    .bind(message)
    .execute(ex)
    .await?;
    Ok(())
}

pub struct Completed<'a> {
    pub card_count: i32,
    pub processing_ms: i64,
    pub note: Option<&'a str>,
}

pub async fn complete(conn: &mut PgConnection, id: Uuid, c: &Completed<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE documents SET status = 'completed', stage = 'completed', progress = 100, \
         stage_message = $4, error_message = NULL, card_count = $2, processing_ms = $3, \
         upload_key = NULL, past_questions_key = NULL, completed_at = now(), updated_at = now() \
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(id)
    .bind(c.card_count)
    .bind(c.processing_ms)
    .bind(c.note.unwrap_or("All done!"))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Terminal failure: mark failed AND give the user back exactly what this job cost, once.
/// `charge_refunded` is flipped in the same statement that decides to refund, so concurrent or
/// repeated calls cannot refund twice.
pub async fn fail_and_refund(pool: &PgPool, id: Uuid, reason: &str) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE documents SET status = 'failed', stage = 'failed', progress = 0, error_message = $2, \
         stage_message = $2, updated_at = now() WHERE id = $1 AND status <> 'completed'",
    )
    .bind(id)
    .bind(reason)
    .execute(&mut *tx)
    .await?;

    let refund: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE documents SET charge_refunded = TRUE \
         WHERE id = $1 AND charge_refunded = FALSE AND status = 'failed' \
         RETURNING user_id, charge_source",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;

    let mut refunded = false;
    if let Some((user_id, source)) = refund {
        match source.as_str() {
            "credit" => {
                sqlx::query("UPDATE users SET premium_credits = premium_credits + 1 WHERE id = $1")
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                refunded = true;
            }
            "free" => {
                sqlx::query(
                    "UPDATE users SET free_generations_used = GREATEST(free_generations_used - 1, 0) WHERE id = $1",
                )
                .bind(user_id)
                .execute(&mut *tx)
                .await?;
                refunded = true;
            }
            _ => {} // subscription: nothing was consumed
        }
    }
    tx.commit().await?;
    Ok(refunded)
}

/// Documents stuck in queued/processing with no recent progress (worker crash, lost enqueue).
pub async fn find_stale<'e>(
    ex: impl PgExecutor<'e>,
    older_than_secs: i64,
    limit: i64,
) -> sqlx::Result<Vec<(Uuid, String, i32)>> {
    sqlx::query_as(
        "SELECT id, status, attempts FROM documents \
         WHERE status IN ('queued', 'processing') AND deleted_at IS NULL \
           AND updated_at < now() - make_interval(secs => $1) \
         ORDER BY updated_at LIMIT $2",
    )
    .bind(older_than_secs as f64)
    .bind(limit)
    .fetch_all(ex)
    .await
}

pub async fn touch<'e>(ex: impl PgExecutor<'e>, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE documents SET updated_at = now() WHERE id = $1")
        .bind(id)
        .execute(ex)
        .await?;
    Ok(())
}
