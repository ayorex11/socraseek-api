use std::{convert::Infallible, time::Duration};

use axum::{
    extract::{Multipart, Path, Query, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    Json,
};
use futures::Stream;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    infra::hub::ProgressEvent,
    middleware::auth::AuthUser,
    state::AppState,
    util::text::clean_title,
};

use super::{
    models::*,
    repository as repo,
    service::{self, Upload},
};

const SSE_MAX_LIFETIME: Duration = Duration::from_secs(15 * 60);

// ---------------------------------------------------------------- upload

/// Read one multipart file field into memory with a HARD size cap, bailing out as soon as the cap
/// is crossed. Trade-off: the object is buffered (<= `max_upload_bytes`, 10 MiB by default) rather
/// than streamed to S3 as a multipart upload; total RAM is bounded by `max_concurrent_uploads`
/// permits, and it lets us verify the magic bytes before anything is persisted. If the limit
/// grows well past ~50 MiB, switch to S3 multipart upload (create_multipart_upload/upload_part).
async fn read_file_field(
    field: &mut axum::extract::multipart::Field<'_>,
    max: usize,
    allowed: &[FileKind],
) -> AppResult<Upload> {
    let filename = field.file_name().unwrap_or("upload").to_string();
    let mut buf: Vec<u8> = Vec::new();
    let mut kind: Option<FileKind> = None;
    while let Some(chunk) = field.chunk().await.map_err(map_multipart)? {
        if buf.len() + chunk.len() > max {
            return Err(AppError::PayloadTooLarge);
        }
        buf.extend_from_slice(&chunk);
        if kind.is_none() && buf.len() >= 8 {
            kind = sniff_kind(&buf);
            if kind.map(|k| !allowed.contains(&k)).unwrap_or(true) {
                return Err(AppError::Unsupported("unsupported or mismatched file type".into()));
            }
        }
    }
    let kind = kind
        .or_else(|| sniff_kind(&buf))
        .filter(|k| allowed.contains(k))
        .ok_or_else(|| AppError::Unsupported("unsupported or mismatched file type".into()))?;
    if buf.is_empty() {
        return Err(AppError::BadRequest("file is empty".into()));
    }
    Ok(Upload { kind, bytes: buf, filename })
}

fn map_multipart(e: axum::extract::multipart::MultipartError) -> AppError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        AppError::PayloadTooLarge
    } else {
        AppError::BadRequest("malformed upload".into())
    }
}

pub async fn create(
    State(st): State<AppState>,
    user: AuthUser,
    mut mp: Multipart,
) -> AppResult<impl IntoResponse> {
    // The quota check runs right after the multipart fields are read (use_credit is one of them) and before anything touches storage.
    let mut use_credit = false;

    // Bound concurrent in-memory buffering across all users.
    let _permit = tokio::time::timeout(
        Duration::from_secs(5),
        st.upload_permits.clone().acquire_owned(),
    )
    .await
    .map_err(|_| AppError::TooManyRequests { retry_after_secs: 5 })?
    .map_err(AppError::internal)?;

    let max = st.cfg.max_upload_bytes;
    let mut study: Option<Upload> = None;
    let mut past: Option<Upload> = None;
    let mut title: Option<String> = None;

    while let Some(mut field) = mp.next_field().await.map_err(map_multipart)? {
        match field.name().unwrap_or("") {
            "study_material" => {
                study = Some(read_file_field(&mut field, max, &[FileKind::Pdf, FileKind::Docx]).await?)
            }
            "past_questions" => {
                past = Some(
                    read_file_field(
                        &mut field,
                        max,
                        &[FileKind::Pdf, FileKind::Docx, FileKind::Png, FileKind::Jpeg],
                    )
                    .await?,
                )
            }
            "document_title" => {
                let t = field.text().await.map_err(map_multipart)?;
                if t.len() <= 500 {
                    title = Some(t);
                }
            }
            "use_credit" | "use_premium" => {
                let v = field.text().await.map_err(map_multipart)?;
                use_credit = v.trim().eq_ignore_ascii_case("true");
            }
            _ => {}
        }
    }

    let study = study.ok_or_else(|| AppError::BadRequest("study_material is required".into()))?;
    service::quota_precheck(&user, use_credit)?;

    let title = clean_title(title.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&study.filename));

    let study_key = format!("uploads/{}/{}.{}", user.id, Uuid::new_v4(), study.kind.ext());
    let past_key = past
        .as_ref()
        .map(|p| format!("uploads/{}/{}.{}", user.id, Uuid::new_v4(), p.kind.ext()));

    st.storage
        .put(&study_key, study.bytes.clone(), study.kind.content_type())
        .await
        .map_err(AppError::from)?;
    if let (Some(p), Some(k)) = (&past, &past_key) {
        if let Err(e) = st.storage.put(k, p.bytes.clone(), p.kind.content_type()).await {
            st.storage.delete(&study_key).await;
            return Err(e.into());
        }
    }
    drop(_permit); // buffers are about to be dropped; free the slot

    let created = service::create_document(
        &st,
        user.id,
        use_credit,
        &title,
        &study,
        &study_key,
        past.as_ref().zip(past_key.as_deref()),
    )
    .await;

    let id = match created {
        Ok(id) => id,
        Err(e) => {
            // The charge never committed; don't leave orphaned uploads behind.
            st.storage.delete(&study_key).await;
            if let Some(k) = &past_key {
                st.storage.delete(k).await;
            }
            return Err(e);
        }
    };

    let doc = repo::find(&st.db, id).await?.ok_or(AppError::NotFound)?;
    metrics::counter!("documents_created_total").increment(1);
    Ok((StatusCode::ACCEPTED, Json(DocumentSummary::from(&doc))))
}

// ---------------------------------------------------------------- reads

pub async fn list(
    State(st): State<AppState>,
    user: AuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<DocumentSummary>>> {
    let limit = q.limit.unwrap_or(30).clamp(1, 100);
    let docs = repo::list_for_user(&st.db, user.id, q.before, limit).await?;
    let next_before = if docs.len() as i64 == limit { docs.last().map(|d| d.created_at) } else { None };
    Ok(Json(Page { items: docs.iter().map(DocumentSummary::from).collect(), next_before }))
}

pub async fn get(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<DocumentDetail>> {
    let doc = service::load_visible(&st, &user, id).await?;
    Ok(Json(service::detail(&st, &user, &doc).await?))
}

pub async fn delete(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    service::delete(&st, &user, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_visibility(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<VisibilityReq>,
) -> AppResult<StatusCode> {
    if !repo::set_visibility(&st.db, id, user.id, req.is_public).await? {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- SSE

fn sse_event(ev: &ProgressEvent) -> Event {
    Event::default()
        .event("progress")
        .json_data(ev)
        .unwrap_or_else(|_| Event::default().comment("serialization error"))
}

async fn snapshot(st: &AppState, id: Uuid) -> Option<ProgressEvent> {
    let d = repo::find(&st.db, id).await.ok().flatten()?;
    Some(ProgressEvent {
        doc_id: d.id,
        user_id: d.user_id,
        status: d.status,
        stage: d.stage,
        progress: d.progress,
        message: d.stage_message.or(d.error_message),
    })
}

/// Progress for one document. Multi-node safe: events come from Redis pub/sub via the hub.
/// We subscribe *before* reading the DB snapshot so no update can fall in the gap.
pub async fn events_one(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let doc = repo::find(&st.db, id).await?.ok_or(AppError::NotFound)?;
    if doc.user_id != user.id {
        return Err(AppError::NotFound);
    }
    let mut rx = st.hub.subscribe();
    let shutdown = st.shutdown.clone();

    let stream = async_stream::stream! {
        if let Some(s) = snapshot(&st, id).await {
            let done = s.is_terminal();
            yield Ok(sse_event(&s));
            if done { return; }
        }
        let deadline = tokio::time::Instant::now() + SSE_MAX_LIFETIME;
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep_until(deadline) => {
                    yield Ok(Event::default().event("timeout").data("reconnect"));
                    break;
                }
                msg = rx.recv() => match msg {
                    Ok(ev) if ev.doc_id == id => {
                        let done = ev.is_terminal();
                        yield Ok(sse_event(&ev));
                        if done { break; }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => {
                        // We missed events: the DB row is the source of truth.
                        if let Some(s) = snapshot(&st, id).await {
                            let done = s.is_terminal();
                            yield Ok(sse_event(&s));
                            if done { break; }
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

/// Progress for all of the user's documents (dashboard). Never "completes": the client keeps it
/// open; it is bounded by `SSE_MAX_LIFETIME` and the client's automatic reconnect.
pub async fn events_all(
    State(st): State<AppState>,
    user: AuthUser,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut rx = st.hub.subscribe();
    let shutdown = st.shutdown.clone();
    let user_id = user.id;

    let stream = async_stream::stream! {
        let deadline = tokio::time::Instant::now() + SSE_MAX_LIFETIME;
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep_until(deadline) => {
                    yield Ok(Event::default().event("timeout").data("reconnect"));
                    break;
                }
                msg = rx.recv() => match msg {
                    Ok(ev) if ev.user_id == user_id => yield Ok(sse_event(&ev)),
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => {
                        yield Ok(Event::default().event("resync").data("refetch"));
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}
