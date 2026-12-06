use axum::{
    extract::{Query, State},
    Json,
};

use crate::{error::AppResult, middleware::auth::AuthUser, state::AppState};

use super::{models::*, service};

pub async fn feed(
    State(st): State<AppState>,
    user: AuthUser,
    Query(q): Query<FeedQuery>,
) -> AppResult<Json<CommunityPage>> {
    Ok(Json(service::feed(&st, &user, q).await?))
}
