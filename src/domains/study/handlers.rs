use axum::{
    extract::{Path, State},
    Json,
};
use uuid::Uuid;

use crate::{error::AppResult, middleware::auth::AuthUser, state::AppState};

use super::{models::*, service};

pub async fn summary(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<SummaryItem>>> {
    Ok(Json(service::summary(&st, &user).await?))
}

pub async fn ai_quota(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<AiQuotaResp>> {
    Ok(Json(service::ai_quota(&st, &user).await?))
}

pub async fn cards(State(st): State<AppState>, user: AuthUser, Path(doc_id): Path<Uuid>) -> AppResult<Json<CardsResp>> {
    Ok(Json(service::cards(&st, &user, doc_id).await?))
}

pub async fn export(
    State(st): State<AppState>,
    user: AuthUser,
    Path(doc_id): Path<Uuid>,
) -> AppResult<impl axum::response::IntoResponse> {
    let (name, bytes) = service::export(&st, &user, doc_id).await?;
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string(),
            ),
            (axum::http::header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}.docx\"")),
            (axum::http::header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        bytes,
    ))
}

pub async fn review(
    State(st): State<AppState>,
    user: AuthUser,
    Path(doc_id): Path<Uuid>,
    Json(req): Json<ReviewReq>,
) -> AppResult<Json<ReviewResp>> {
    Ok(Json(service::review(&st, &user, doc_id, req).await?))
}

pub async fn attempts(State(st): State<AppState>, user: AuthUser, Path(doc_id): Path<Uuid>) -> AppResult<Json<Vec<AttemptDto>>> {
    Ok(Json(service::attempts(&st, &user, doc_id).await?))
}

pub async fn probe(
    State(st): State<AppState>,
    user: AuthUser,
    Path((doc_id, card_id)): Path<(Uuid, i64)>,
    Json(req): Json<ProbeReq>,
) -> AppResult<Json<ProbeResp>> {
    Ok(Json(service::probe(&st, &user, doc_id, card_id, req).await?))
}

pub async fn grade(
    State(st): State<AppState>,
    user: AuthUser,
    Path(doc_id): Path<Uuid>,
    Json(req): Json<AiGradeReq>,
) -> AppResult<Json<AiGradeResp>> {
    Ok(Json(service::ai_grade(&st, &user, doc_id, req).await?))
}
