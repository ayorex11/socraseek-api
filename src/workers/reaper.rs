//! Recovers documents whose job was lost (Redis flush, crash between DB commit and enqueue,
//! worker killed mid-run). The `updated_at` heartbeat written by every stage tells us when a job
//! has really gone quiet. A Redis lock keeps multiple nodes from doing the same sweep.

use std::time::Duration;

use crate::state::AppState;

use super::{
    document_job::{finalize_failure, MAX_ATTEMPTS},
    jobs::enqueue_document,
};
use crate::domains::documents::repository as docs;

const STALE_AFTER_SECS: i64 = 15 * 60;
const SWEEP_EVERY: Duration = Duration::from_secs(60);

pub async fn run(st: AppState) {
    loop {
        tokio::select! {
            _ = st.shutdown.cancelled() => return,
            _ = tokio::time::sleep(SWEEP_EVERY) => {}
        }
        let mut conn = st.redis.clone();
        let got: redis::RedisResult<Option<String>> = redis::cmd("SET")
            .arg("socraseek:reaper:lock")
            .arg("1")
            .arg("NX")
            .arg("EX")
            .arg(50)
            .query_async(&mut conn)
            .await;
        if !matches!(got, Ok(Some(_))) {
            continue;
        }
        if let Err(e) = sweep(&st).await {
            tracing::error!(error = %e, "reaper sweep failed");
        }
    }
}

async fn sweep(st: &AppState) -> anyhow::Result<()> {
    for (id, status, attempts) in docs::find_stale(&st.db, STALE_AFTER_SECS, 50).await? {
        if attempts >= MAX_ATTEMPTS + 1 {
            // Out of retries: fail + refund via the normal terminal path.
            if let Some(job) = docs::claim(&st.db, id).await? {
                finalize_failure(st, &job, "Processing timed out. Your credit was returned; please try again.").await;
            }
            continue;
        }
        tracing::warn!(doc_id = %id, %status, attempts, "re-enqueueing stale document");
        docs::touch(&st.db, id).await?;
        enqueue_document(st, id).await?;
        metrics::counter!("reaper_reenqueued_total").increment(1);
    }
    Ok(())
}

/// Single-instance recovery after a restart: whatever was queued or mid-flight when the process
/// died is re-enqueued immediately instead of waiting for the staleness window. Safe to run twice
/// (`claim` is idempotent), so it is harmless if the queue did survive.
pub async fn recover_on_boot(st: &AppState) -> anyhow::Result<()> {
    let ids: Vec<(uuid::Uuid,)> = sqlx::query_as(
        "SELECT id FROM documents WHERE status IN ('queued', 'processing') AND deleted_at IS NULL ORDER BY created_at",
    )
    .fetch_all(&st.db)
    .await?;
    for (id,) in &ids {
        docs::touch(&st.db, *id).await?;
        enqueue_document(st, *id).await?;
    }
    if !ids.is_empty() {
        tracing::warn!(count = ids.len(), "re-enqueued unfinished documents after start-up");
    }
    Ok(())
}
