//! Builds and runs the apalis workers + reaper until the shutdown token fires.

use std::time::Duration;

use anyhow::Result;
use apalis::prelude::*;
use apalis_redis::RedisStorage;

/// How often each worker asks Redis for new jobs. Every poll is a network round trip to hosted Redis,
/// so polling each second burned gigabytes of outbound traffic a month for no benefit; a job starting
/// up to five seconds later is invisible next to a generation that takes tens of seconds.
const QUEUE_POLL: Duration = Duration::from_secs(5);

use crate::state::AppState;

use super::{document_job::process_document, email_job::send_email, reaper};

pub async fn run(st: AppState) -> Result<()> {
    if st.cfg.recover_on_boot {
        if let Err(e) = reaper::recover_on_boot(&st).await {
            tracing::error!(error = %e, "start-up recovery failed; the reaper will catch up");
        }
    }
    tokio::spawn(reaper::run(st.clone()));

    // A dropped Redis/Postgres connection must not take the whole process down: rebuild the
    // workers with a growing back-off until shutdown. (Jobs in flight are re-queued by the reaper.)
    let mut delay = Duration::from_secs(2);
    loop {
        let started = std::time::Instant::now();
        match run_once(&st).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                if st.shutdown.is_cancelled() {
                    return Ok(());
                }
                if started.elapsed() > Duration::from_secs(120) {
                    delay = Duration::from_secs(2); // it ran fine for a while; reset
                }
                tracing::error!(error = %e, retry_in = ?delay, "job workers stopped; restarting");
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = st.shutdown.cancelled() => return Ok(()),
                }
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        }
    }
}

async fn run_once(st: &AppState) -> Result<()> {
    let docs_worker = WorkerBuilder::new("socraseek-documents")
        .backend(RedisStorage::clone(&st.queues.documents).poll_with_interval(QUEUE_POLL))
        .concurrency(st.cfg.worker_concurrency)
        .data(st.clone())
        .build(process_document);

    let mail_worker = WorkerBuilder::new("socraseek-emails")
        .backend(RedisStorage::clone(&st.queues.emails).poll_with_interval(QUEUE_POLL))
        .concurrency(2)
        .data(st.clone())
        .build(send_email);

    let s1 = st.shutdown.clone();
    let s2 = st.shutdown.clone();
    let (a, b) = tokio::join!(
        docs_worker.run_until(async move {
            s1.cancelled().await;
            Ok::<(), WorkerError>(())
        }),
        mail_worker.run_until(async move {
            s2.cancelled().await;
            Ok::<(), WorkerError>(())
        }),
    );
    a?;
    b?;
    Ok(())
}