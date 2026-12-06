use redis::AsyncCommands;

use crate::{domains::auth::models::User, error::AppResult, state::AppState};

use super::{models::*, repository};

const FIRST_PAGE_TTL_SECS: u64 = 60;

/// The first page is what almost every visitor loads, so it is cached in Redis for a minute per
/// tier (subscribed / not). Deeper pages are cursor-paginated straight from Postgres.
pub async fn feed(st: &AppState, viewer: &User, q: FeedQuery) -> AppResult<CommunityPage> {
    let limit = q.limit.unwrap_or(20).clamp(1, 50);
    let subscribed = viewer.has_active_subscription();
    let cache_key = format!("community:first:{}:{}", subscribed as u8, limit);

    if q.before.is_none() {
        let mut conn = st.redis.clone();
        let cached: redis::RedisResult<Option<String>> = conn.get(&cache_key).await;
        if let Ok(Some(json)) = cached {
            if let Ok(page) = serde_json::from_str::<CommunityPage>(&json) {
                return Ok(page);
            }
        }
    }

    let items = repository::feed(&st.db, subscribed, q.before, limit).await?;
    let next_before = if items.len() as i64 == limit { items.last().map(|i| i.created_at) } else { None };
    let page = CommunityPage { items, next_before };

    if q.before.is_none() {
        if let Ok(json) = serde_json::to_string(&page) {
            let mut conn = st.redis.clone();
            let res: redis::RedisResult<()> = conn.set_ex(&cache_key, json, FIRST_PAGE_TTL_SECS).await;
            if let Err(e) = res {
                tracing::warn!(error = %e, "community cache write failed");
            }
        }
    }
    Ok(page)
}
