//! Shared application state. Everything inside is cheap to clone (pools / Arcs).

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use apalis_redis::RedisStorage;
use secrecy::ExposeSecret;
use sqlx::{postgres::PgPoolOptions, PgPool};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{
    config::Config,
    infra::{
        email::Mailer, gemini::Gemini, hub::ProgressHub, bachs::Bachs, storage::Storage,
    },
    workers::jobs::{ProcessDocument, SendEmail},
};

#[derive(Clone)]
pub struct Queues {
    pub documents: RedisStorage<ProcessDocument>,
    pub emails: RedisStorage<SendEmail>,
}

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub db: PgPool,
    pub redis: redis::aio::ConnectionManager,
    pub redis_client: redis::Client,
    pub http: reqwest::Client,
    pub storage: Storage,
    pub hub: ProgressHub,
    pub gemini: Gemini,
    pub mailer: Mailer,
    pub bachs: Bachs,
    pub queues: Queues,
    /// Bounds how many uploads may be buffered in RAM at once (max_upload_bytes each).
    pub upload_permits: Arc<Semaphore>,
    pub shutdown: CancellationToken,
}

impl AppState {
    pub async fn init(cfg: Config) -> Result<Self> {
        let cfg = Arc::new(cfg);

        let db = PgPoolOptions::new()
            .max_connections(cfg.db_max_connections)
            // Neon/free Postgres suspends when idle; waking it takes several seconds.
            .acquire_timeout(Duration::from_secs(cfg.db_acquire_timeout_secs))
            .idle_timeout(Duration::from_secs(300))
            .max_lifetime(Duration::from_secs(1800))
            .after_connect(|conn, _meta| {
                Box::pin(async move {
                    // A runaway query must not hold a connection (and a row lock) forever.
                    sqlx::query("SET statement_timeout = '15s'")
                        .execute(&mut *conn)
                        .await?;
                    Ok(())
                })
            })
            .connect(cfg.database_url.expose_secret())
            .await
            .context("connecting to postgres")?;

        let redis_client =
            redis::Client::open(cfg.redis_url.expose_secret()).context("redis url")?;
        // redis-rs defaults to a 500 ms response timeout, which hosted Redis reached over a
        // long-distance link (e.g. Lagos -> us-east) regularly exceeds, killing the job worker.
        let redis = redis::aio::ConnectionManager::new_with_config(
            redis_client.clone(),
            redis::aio::ConnectionManagerConfig::new()
                .set_response_timeout(Some(Duration::from_secs(cfg.redis_timeout_secs)))
                .set_connection_timeout(Some(Duration::from_secs(cfg.redis_timeout_secs))),
        )
        .await
        .context("connecting to redis")?;

        let http = reqwest::Client::builder()
            .user_agent("socraseek-api/0.1")
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(8)
            .build()
            .context("building http client")?;

        let storage = Storage::new(&cfg);
        let hub = ProgressHub::new(redis.clone());
        let gemini = Gemini::new(
            http.clone(),
            cfg.gemini_api_key.clone(),
            cfg.gemini_model.clone(),
            cfg.gemini_fallback_model.clone(),
            cfg.gemini_base_url.clone(),
        );
        let mailer = Mailer::new(
            http.clone(),
            cfg.brevo_api_key.clone(),
            cfg.email_from.clone(),
            cfg.email_from_name.clone(),
        );
        let bachs = Bachs::new(http.clone(), cfg.bachs_api_key.clone(), cfg.bachs_base_url.clone());

        let queues = Queues {
            documents: RedisStorage::new(redis.clone()),
            emails: RedisStorage::new(redis.clone()),
        };

        Ok(Self {
            upload_permits: Arc::new(Semaphore::new(cfg.max_concurrent_uploads)),
            cfg,
            db,
            redis,
            redis_client,
            http,
            storage,
            hub,
            gemini,
            mailer,
            bachs,
            queues,
            shutdown: CancellationToken::new(),
        })
    }
}