//! E-mail delivery worker. Failures are retried with exponential back-off by re-enqueueing a
//! delayed copy (so a slow provider never blocks a worker slot), then dropped after the limit.

use std::time::Duration;

use apalis::prelude::*;

use crate::state::AppState;

use super::jobs::SendEmail;

const MAX_FAILED_ATTEMPTS: u32 = 5;

pub async fn send_email(job: SendEmail, st: Data<AppState>) -> Result<(), BoxDynError> {
    match st.mailer.send(&job.to, &job.subject, &job.body, job.html.as_deref()).await {
        Ok(()) => {
            metrics::counter!("emails_sent_total").increment(1);
            Ok(())
        }
        Err(e) => {
            let failed = job.failed_attempts + 1;
            if failed >= MAX_FAILED_ATTEMPTS {
                tracing::error!(error = %e, subject = %job.subject, "e-mail dropped after repeated failures");
                metrics::counter!("emails_dropped_total").increment(1);
                return Ok(());
            }
            let delay = Duration::from_secs(15 * (1u64 << failed)); // 30s, 60s, 120s, 240s
            tracing::warn!(error = %e, failed, ?delay, "e-mail failed; will retry");
            let mut q = st.queues.emails.clone();
            let retry = SendEmail { failed_attempts: failed, ..job };
            let shutdown = st.shutdown.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = shutdown.cancelled() => {}
                    _ = tokio::time::sleep(delay) => {
                        if let Err(e) = q.push(retry).await {
                            tracing::error!(error = %e, "failed to re-enqueue e-mail retry");
                        }
                    }
                }
            });
            Ok(())
        }
    }
}