use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use super::models::{AttemptDto, CardRow, SummaryRow, TopicScore};

pub async fn cards_for_user<'e>(ex: impl PgExecutor<'e>, user_id: Uuid, doc_id: Uuid) -> sqlx::Result<Vec<CardRow>> {
    sqlx::query_as(
        "SELECT c.id, c.position, c.topic, c.question, c.answer, c.hints, c.deeper_question, \
                c.deeper_answer, p.level, p.due_at \
         FROM cards c LEFT JOIN card_progress p ON p.card_id = c.id AND p.user_id = $1 \
         WHERE c.document_id = $2 ORDER BY c.position",
    )
    .bind(user_id)
    .bind(doc_id)
    .fetch_all(ex)
    .await
}

/// (id, topic) for the requested ids that really belong to the document.
pub async fn cards_in_doc<'e>(ex: impl PgExecutor<'e>, doc_id: Uuid, ids: &[i64]) -> sqlx::Result<Vec<(i64, String)>> {
    sqlx::query_as("SELECT id, topic FROM cards WHERE document_id = $1 AND id = ANY($2)")
        .bind(doc_id)
        .bind(ids)
        .fetch_all(ex)
        .await
}

pub async fn levels<'e>(ex: impl PgExecutor<'e>, user_id: Uuid, ids: &[i64]) -> sqlx::Result<HashMap<i64, i16>> {
    let rows: Vec<(i64, i16)> =
        sqlx::query_as("SELECT card_id, level FROM card_progress WHERE user_id = $1 AND card_id = ANY($2)")
            .bind(user_id)
            .bind(ids)
            .fetch_all(ex)
            .await?;
    Ok(rows.into_iter().collect())
}

pub async fn upsert_progress(
    conn: &mut PgConnection,
    user_id: Uuid,
    card_id: i64,
    level: i16,
    due_at: DateTime<Utc>,
    grade: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO card_progress (user_id, card_id, level, due_at, seen_count, got_count, missed_count, last_grade) \
         VALUES ($1, $2, $3, $4, 1, ($5 = 'got')::int, ($5 = 'missed')::int, $5) \
         ON CONFLICT (user_id, card_id) DO UPDATE SET \
            level = EXCLUDED.level, due_at = EXCLUDED.due_at, last_grade = EXCLUDED.last_grade, \
            last_seen_at = now(), seen_count = card_progress.seen_count + 1, \
            got_count = card_progress.got_count + EXCLUDED.got_count, \
            missed_count = card_progress.missed_count + EXCLUDED.missed_count",
    )
    .bind(user_id)
    .bind(card_id)
    .bind(level)
    .bind(due_at)
    .bind(grade)
    .execute(conn)
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_attempt<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    doc_id: Uuid,
    got: i32,
    partial: i32,
    missed: i32,
    total: i32,
    percentage: i32,
    by_topic: &[TopicScore],
) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO test_attempts (user_id, document_id, got, partial, missed, total, percentage, by_topic) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id",
    )
    .bind(user_id)
    .bind(doc_id)
    .bind(got)
    .bind(partial)
    .bind(missed)
    .bind(total)
    .bind(percentage)
    .bind(serde_json::json!(by_topic))
    .fetch_one(ex)
    .await
}

pub async fn attempts<'e>(ex: impl PgExecutor<'e>, user_id: Uuid, doc_id: Uuid) -> sqlx::Result<Vec<AttemptDto>> {
    sqlx::query_as(
        "SELECT id, got, partial, missed, total, percentage, created_at FROM test_attempts \
         WHERE user_id = $1 AND document_id = $2 ORDER BY created_at DESC LIMIT 50",
    )
    .bind(user_id)
    .bind(doc_id)
    .fetch_all(ex)
    .await
}

/// One grouped query for the dashboard: the user's own finished sets, plus public sets they have
/// started studying. `due` counts cards whose review time has come.
pub async fn summary<'e>(ex: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<Vec<SummaryRow>> {
    sqlx::query_as(
        "SELECT d.id AS document_id, d.title, d.card_count AS total, \
                COUNT(p.card_id) AS started, \
                COUNT(p.card_id) FILTER (WHERE p.due_at <= now()) AS due, \
                COUNT(p.card_id) FILTER (WHERE p.level >= 4) AS mastered \
         FROM documents d \
         LEFT JOIN cards c ON c.document_id = d.id \
         LEFT JOIN card_progress p ON p.card_id = c.id AND p.user_id = $1 \
         WHERE d.deleted_at IS NULL AND d.status = 'completed' \
           AND (d.user_id = $1 OR p.user_id IS NOT NULL) \
         GROUP BY d.id ORDER BY d.created_at DESC LIMIT 100",
    )
    .bind(user_id)
    .fetch_all(ex)
    .await
}

pub async fn card_for_probe<'e>(ex: impl PgExecutor<'e>, doc_id: Uuid, card_id: i64) -> sqlx::Result<Option<(String, String, Option<String>)>> {
    sqlx::query_as("SELECT question, answer, source FROM cards WHERE document_id = $1 AND id = $2")
        .bind(doc_id)
        .bind(card_id)
        .fetch_optional(ex)
        .await
}

pub struct NewCard {
    pub topic: String,
    pub question: String,
    pub answer: String,
    pub hints: Vec<String>,
    pub deeper_question: String,
    pub deeper_answer: String,
    /// Verbatim excerpt of the material that supports the answer (None for older cards).
    pub source: Option<String>,
}

/// Replaces any existing cards (worker retries cannot create duplicates).
pub async fn replace_cards(conn: &mut PgConnection, doc_id: Uuid, cards: &[NewCard]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM cards WHERE document_id = $1")
        .bind(doc_id)
        .execute(&mut *conn)
        .await?;
    for (i, c) in cards.iter().enumerate() {
        sqlx::query(
            "INSERT INTO cards (document_id, position, topic, question, answer, hints, deeper_question, deeper_answer, source) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind(doc_id)
        .bind(i as i32)
        .bind(&c.topic)
        .bind(&c.question)
        .bind(&c.answer)
        .bind(serde_json::json!(c.hints))
        .bind(&c.deeper_question)
        .bind(&c.deeper_answer)
        .bind(&c.source)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// (id, question, reference answer) for the given cards of one document.
pub async fn cards_for_grading<'e>(ex: impl PgExecutor<'e>, doc_id: Uuid, ids: &[i64]) -> sqlx::Result<Vec<(i64, String, String)>> {
    sqlx::query_as("SELECT id, question, answer FROM cards WHERE document_id = $1 AND id = ANY($2)")
        .bind(doc_id)
        .bind(ids)
        .fetch_all(ex)
        .await
}

pub async fn find_ai_grading<'e>(ex: impl PgExecutor<'e>, user_id: Uuid, hash: &str) -> sqlx::Result<Option<serde_json::Value>> {
    let row: Option<(serde_json::Value,)> = sqlx::query_as("SELECT response FROM ai_gradings WHERE user_id = $1 AND input_hash = $2")
        .bind(user_id)
        .bind(hash)
        .fetch_optional(ex)
        .await?;
    Ok(row.map(|r| r.0))
}

pub async fn ai_gradings_last_day<'e>(ex: impl PgExecutor<'e>, user_id: Uuid) -> sqlx::Result<i64> {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM ai_gradings WHERE user_id = $1 AND created_at > now() - interval '24 hours'")
        .bind(user_id)
        .fetch_one(ex)
        .await?;
    Ok(n)
}

pub async fn insert_ai_grading<'e>(
    ex: impl PgExecutor<'e>,
    user_id: Uuid,
    doc_id: Uuid,
    hash: &str,
    response: &serde_json::Value,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO ai_gradings (user_id, document_id, input_hash, response) VALUES ($1, $2, $3, $4) ON CONFLICT (user_id, input_hash) DO NOTHING")
        .bind(user_id)
        .bind(doc_id)
        .bind(hash)
        .bind(response)
        .execute(ex)
        .await?;
    Ok(())
}
