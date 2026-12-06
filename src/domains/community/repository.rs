use chrono::{DateTime, Utc};
use sqlx::PgExecutor;

use super::models::CommunityItem;

/// One query: study sets joined with their author. No per-row lookups (the
/// Django feed fetched each document's quiz and owner separately). Backed by the partial index
/// `documents_community_idx`.
pub async fn feed<'e>(
    ex: impl PgExecutor<'e>,
    viewer_subscribed: bool,
    before: Option<DateTime<Utc>>,
    limit: i64,
) -> sqlx::Result<Vec<CommunityItem>> {
    sqlx::query_as::<_, CommunityItem>(
        "SELECT d.id, d.title, u.username AS author, d.is_premium_generation, \
                d.card_count, d.created_at \
         FROM documents d JOIN users u ON u.id = d.user_id \
         WHERE d.is_public AND d.deleted_at IS NULL AND d.status = 'completed' \
           AND ($1 OR NOT d.is_premium_generation) \
           AND ($2::timestamptz IS NULL OR d.created_at < $2) \
         ORDER BY d.created_at DESC LIMIT $3",
    )
    .bind(viewer_subscribed)
    .bind(before)
    .bind(limit)
    .fetch_all(ex)
    .await
}
