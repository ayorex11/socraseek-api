//! Job payloads and the enqueue helpers used by request handlers.

use anyhow::{anyhow, Result};
use apalis::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessDocument {
    pub doc_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendEmail {
    pub to: String,
    pub subject: String,
    pub body: String,
    /// Branded HTML alternative; `body` is the plain-text part. Absent on jobs queued earlier.
    #[serde(default)]
    pub html: Option<String>,
    /// How many delivery attempts have already failed (drives back-off and the give-up point).
    #[serde(default)]
    pub failed_attempts: u32,
}

pub async fn enqueue_document(st: &AppState, doc_id: Uuid) -> Result<()> {
    let mut q = st.queues.documents.clone();
    q.push(ProcessDocument { doc_id })
        .await
        .map_err(|e| anyhow!("enqueue document job: {e}"))?;
    Ok(())
}

/// Never fails the caller: a lost e-mail must not turn a successful signup into a 500.
pub async fn enqueue_email(st: &AppState, to: &str, subject: &str, body: String) {
    let mut q = st.queues.emails.clone();
    let job = SendEmail { to: to.to_string(), subject: subject.to_string(), body, html: None, failed_attempts: 0 };
    if let Err(e) = q.push(job).await {
        tracing::error!(error = %e, "failed to enqueue e-mail job");
    }
}

/// Queues a branded e-mail (HTML + plain-text alternative). Never fails the caller either.
pub async fn enqueue_branded(st: &AppState, to: &str, subject: &str, email: &crate::infra::email_template::Email) {
    let mut q = st.queues.emails.clone();
    let job = SendEmail {
        to: to.to_string(),
        subject: subject.to_string(),
        body: email.text(),
        html: Some(email.html(&st.cfg.frontend_url)),
        failed_attempts: 0,
    };
    if let Err(e) = q.push(job).await {
        tracing::error!(error = %e, "failed to enqueue e-mail job");
    }
}