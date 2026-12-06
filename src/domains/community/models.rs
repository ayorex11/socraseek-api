use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct CommunityItem {
    pub id: Uuid,
    pub title: String,
    /// Username only: no e-mail or real name is ever exposed.
    pub author: String,
    pub is_premium_generation: bool,
    pub card_count: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CommunityPage {
    pub items: Vec<CommunityItem>,
    pub next_before: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct FeedQuery {
    pub limit: Option<i64>,
    pub before: Option<DateTime<Utc>>,
}
