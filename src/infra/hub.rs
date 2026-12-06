//! Cross-node progress fan-out.
//!
//! Workers `PUBLISH` progress events to one Redis channel. Every API instance runs ONE
//! subscriber task that re-broadcasts into an in-process `tokio::sync::broadcast`, and each
//! SSE connection just subscribes to that local channel and filters. Trade-off: one Redis
//! connection per node instead of one per SSE client, at the cost of each client filtering
//! events it does not care about (cheap: a UUID compare). Slow clients that lag simply
//! re-read the document row from Postgres, which is the source of truth.

use futures::StreamExt;
use redis::aio::ConnectionManager;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const CHANNEL: &str = "socraseek:progress";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub doc_id: Uuid,
    pub user_id: Uuid,
    pub status: String,
    pub stage: String,
    pub progress: i16,
    pub message: Option<String>,
}

impl ProgressEvent {
    pub fn is_terminal(&self) -> bool {
        self.status == "completed" || self.status == "failed"
    }
}

#[derive(Clone)]
pub struct ProgressHub {
    tx: broadcast::Sender<Arc<ProgressEvent>>,
    publisher: ConnectionManager,
}

impl ProgressHub {
    pub fn new(publisher: ConnectionManager) -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx, publisher }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<ProgressEvent>> {
        self.tx.subscribe()
    }

    /// Publishing is best-effort: progress is advisory, the DB row is authoritative.
    pub async fn publish(&self, ev: &ProgressEvent) {
        let Ok(payload) = serde_json::to_string(ev) else {
            return;
        };
        let mut conn = self.publisher.clone();
        let res: redis::RedisResult<i64> = redis::cmd("PUBLISH")
            .arg(CHANNEL)
            .arg(payload)
            .query_async(&mut conn)
            .await;
        if let Err(e) = res {
            tracing::warn!(error = %e, "progress publish failed");
        }
    }

    /// Run on API nodes only. Reconnects forever with a small delay.
    pub fn spawn_listener(&self, client: redis::Client, shutdown: CancellationToken) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            loop {
                if shutdown.is_cancelled() {
                    return;
                }
                match client.get_async_pubsub().await {
                    Ok(mut pubsub) => {
                        if let Err(e) = pubsub.subscribe(CHANNEL).await {
                            tracing::warn!(error = %e, "pubsub subscribe failed");
                        } else {
                            let mut stream = pubsub.on_message();
                            loop {
                                tokio::select! {
                                    _ = shutdown.cancelled() => return,
                                    msg = stream.next() => {
                                        let Some(msg) = msg else { break };
                                        let payload: redis::RedisResult<String> = msg.get_payload();
                                        if let Ok(p) = payload {
                                            if let Ok(ev) = serde_json::from_str::<ProgressEvent>(&p) {
                                                // No receivers is fine.
                                                let _ = tx.send(Arc::new(ev));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "pubsub connect failed"),
                }
                tokio::select! {
                    _ = shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        });
    }
}
