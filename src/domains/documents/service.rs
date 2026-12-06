use uuid::Uuid;

use crate::{
    domains::auth::models::{User, FREE_GENERATION_LIMIT},
    error::{AppError, AppResult},
    state::AppState,
    workers::jobs::enqueue_document,
};

use super::{
    models::{Document, DocumentDetail, DocumentSummary, FileKind},
    repository::{self as repo, NewDocument},
};

pub struct Upload {
    pub kind: FileKind,
    pub bytes: Vec<u8>,
    pub filename: String,
}

/// Who may read a document: the owner always; anyone else only if it was explicitly published,
/// finished, and (for premium-generated material) the viewer has an active subscription.
pub fn authorize_view(viewer: &User, doc: &Document) -> AppResult<()> {
    if doc.user_id == viewer.id {
        return Ok(());
    }
    if !(doc.is_public && doc.status == "completed") {
        // Same answer as a missing document: don't reveal that someone else's private id exists.
        return Err(AppError::NotFound);
    }
    if doc.is_premium_generation && !viewer.has_active_subscription() {
        return Err(AppError::PaymentRequired(
            "a premium subscription is required to open this study set".into(),
        ));
    }
    Ok(())
}

pub async fn load_visible(st: &AppState, viewer: &User, id: Uuid) -> AppResult<Document> {
    let doc = repo::find(&st.db, id).await?.ok_or(AppError::NotFound)?;
    authorize_view(viewer, &doc)?;
    Ok(doc)
}

pub async fn detail(st: &AppState, viewer: &User, doc: &Document) -> AppResult<DocumentDetail> {
    let topics = repo::topics(&st.db, doc.id).await?;
    Ok(DocumentDetail {
        meta: DocumentSummary::from(doc),
        topics,
        is_owner: doc.user_id == viewer.id,
    })
}

/// Charge the user and create the document row in ONE transaction.
///
/// `SELECT ... FOR UPDATE` on the user row serialises concurrent uploads by the same user, which
/// closes the check-then-increment race in the Django version (two parallel requests could both
/// pass the "< 3" check, or a stale full-row `save()` could overwrite a credit the webhook had
/// just added). The Redis enqueue cannot join this transaction, so we use an outbox-style
/// pattern: the row is committed as `queued` first, then enqueued; if the enqueue is lost the
/// reaper re-enqueues it.
pub async fn create_document(
    st: &AppState,
    user_id: Uuid,
    use_credit: bool,
    title: &str,
    study: &Upload,
    study_key: &str,
    past: Option<(&Upload, &str)>,
) -> AppResult<Uuid> {
    let mut tx = st.db.begin().await?;

    let (plan, expires, free_used, credits): (String, Option<chrono::DateTime<chrono::Utc>>, i32, i32) =
        sqlx::query_as(
            "SELECT plan, plan_expires_at, free_generations_used, premium_credits \
             FROM users WHERE id = $1 FOR UPDATE",
        )
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;

    let subscribed = plan != "free" && expires.map(|t| t > chrono::Utc::now()).unwrap_or(false);

    let (source, premium) = if subscribed {
        ("subscription", true)
    } else if use_credit {
        if credits <= 0 {
            return Err(AppError::PaymentRequired(
                "no premium credits left; buy a credit or subscribe".into(),
            ));
        }
        sqlx::query("UPDATE users SET premium_credits = premium_credits - 1 WHERE id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        ("credit", true)
    } else if free_used < FREE_GENERATION_LIMIT {
        sqlx::query("UPDATE users SET free_generations_used = free_generations_used + 1 WHERE id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        ("free", false)
    } else {
        return Err(AppError::PaymentRequired(format!(
            "the free plan includes {FREE_GENERATION_LIMIT} documents; upgrade or use a premium credit"
        )));
    };

    let id = repo::insert(
        &mut *tx,
        &NewDocument {
            user_id,
            title,
            original_filename: &study.filename,
            upload_key: study_key,
            study_kind: study.kind.as_db(),
            past_questions_key: past.map(|(_, k)| k),
            past_questions_kind: past.map(|(u, _)| u.kind.as_db()),
            is_premium_generation: premium,
            charge_source: source,
        },
    )
    .await?;
    tx.commit().await?;

    if let Err(e) = enqueue_document(st, id).await {
        // Not fatal: the document is durably `queued`; the reaper will pick it up.
        tracing::error!(doc_id = %id, error = %e, "enqueue failed; reaper will retry");
    }
    Ok(id)
}

/// Cheap, non-locking pre-check so we can refuse before reading/storing a large upload.
/// The authoritative check is the locked one in `create_document`.
pub fn quota_precheck(user: &User, use_credit: bool) -> AppResult<()> {
    if user.has_active_subscription() {
        return Ok(());
    }
    if use_credit {
        if user.premium_credits <= 0 {
            return Err(AppError::PaymentRequired("no premium credits left".into()));
        }
        return Ok(());
    }
    if user.free_generations_used >= FREE_GENERATION_LIMIT {
        return Err(AppError::PaymentRequired(format!(
            "the free plan includes {FREE_GENERATION_LIMIT} documents; upgrade or use a premium credit"
        )));
    }
    Ok(())
}

pub async fn delete(st: &AppState, user: &User, id: Uuid) -> AppResult<()> {
    let keys = repo::soft_delete(&st.db, id, user.id).await?.ok_or(AppError::NotFound)?;
    // The row stays (audit, refund accounting); the files go.
    if let Some(k) = keys.0 {
        st.storage.delete(&k).await;
    }
    if let Some(k) = keys.1 {
        st.storage.delete(&k).await;
    }
    Ok(())
}
