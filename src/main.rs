#![allow(dead_code)] // fields kept for completeness (e.g. mapped DB columns)
//! SocraSeek API.
//!
//! One binary, four modes (`socraseek-api <mode>`):
//!   serve    HTTP API only
//!   worker   background workers + reaper only
//!   migrate  apply database migrations and exit
//!   all      serve + worker in one process (default; fine for a single VPS)

mod config;
mod domains;
mod error;
mod extract;
mod infra;
mod middleware;
mod state;
mod util;
mod workers;

use std::{net::SocketAddr, time::Duration};

use anyhow::{Context, Result};
use axum::{
    extract::State,
    http::{header, HeaderName, HeaderValue, Method, StatusCode},
    middleware::from_fn_with_state,
    routing::get,
    Json, Router,
};
use secrecy::ExposeSecret;
use serde_json::{json, Value};
use tower_http::{
    compression::CompressionLayer,
    cors::CorsLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    set_header::SetResponseHeaderLayer,
    timeout::TimeoutLayer,
    trace::TraceLayer,
};
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

use state::AppState;

#[tokio::main]
async fn main() -> Result<()> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn,tower_http=info".into()))
        .with(fmt::layer().json().with_current_span(false))
        .init();

    let mode = std::env::args().nth(1).unwrap_or_else(|| "all".into());
    let cfg = config::Config::from_env()?;

    if mode == "migrate" {
        let pool = sqlx::PgPool::connect(cfg.database_url.expose_secret()).await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        tracing::info!("migrations applied");
        return Ok(());
    }

    let metrics_addr = cfg.metrics_addr;
    let st = AppState::init(cfg).await?;
    // Apply any new migrations before serving, so a deploy can never run new code against an old
    // schema. sqlx takes a Postgres advisory lock, so two instances starting together are safe.
    if matches!(mode.as_str(), "serve" | "all") {
        sqlx::migrate!("./migrations").run(&st.db).await.context("running migrations")?;
        tracing::info!("migrations up to date");
    }
    metrics_exporter_prometheus::PrometheusBuilder::new()
        .with_http_listener(metrics_addr)
        .install()
        .context("installing prometheus exporter")?;

    // Graceful shutdown: SIGINT/SIGTERM cancels the token; servers drain, workers stop pulling.
    let shutdown = st.shutdown.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        tracing::info!("shutdown signal received");
        shutdown.cancel();
    });

    match mode.as_str() {
        "serve" => serve(st).await,
        "worker" => workers::runtime::run(st).await,
        "all" => {
            let mut worker = tokio::spawn(workers::runtime::run(st.clone()));
            let server = serve(st.clone());
            tokio::pin!(server);
            tokio::select! {
                res = &mut server => {
                    st.shutdown.cancel();
                    let _ = worker.await;
                    res
                }
                res = &mut worker => {
                    // The queue worker died (e.g. Redis was flushed or restarted and the worker
                    // registration vanished). Exit non-zero so the supervisor (Docker
                    // `restart: unless-stopped`) restarts us cleanly instead of serving a
                    // half-dead process that accepts uploads nobody processes.
                    st.shutdown.cancel();
                    let _ = server.await;
                    match res {
                        Ok(Ok(())) => anyhow::bail!("worker stopped unexpectedly"),
                        Ok(Err(e)) => Err(e.context("worker failed")),
                        Err(e) => Err(anyhow::Error::from(e).context("worker task panicked")),
                    }
                }
            }
        }
        other => anyhow::bail!("unknown mode '{other}' (use serve|worker|migrate|all)"),
    }
}

async fn wait_for_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}

fn build_router(st: &AppState) -> Router {
    let origins: Vec<HeaderValue> = st
        .cfg
        .allowed_origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_credentials(true)
        .allow_methods([Method::GET, Method::POST, Method::PATCH, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::ACCEPT,
            HeaderName::from_static("x-device-fingerprint"),
        ])
        .max_age(Duration::from_secs(600));

    let api = Router::new()
        .nest("/auth", domains::auth::routes::router(st))
        .nest("/documents", domains::documents::routes::router(st))
        .nest("/study", domains::study::routes::router(st))
        .nest("/community", domains::community::routes::router())
        .nest("/payments", domains::payments::routes::router(st))
        .nest("/pricing", domains::pricing::router())
        .nest("/admin", domains::admin::router());

    let sec = |name: &'static str, value: &'static str| {
        SetResponseHeaderLayer::if_not_present(HeaderName::from_static(name), HeaderValue::from_static(value))
    };

    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .nest("/api/v1", api)
        .layer(from_fn_with_state(st.clone(), middleware::csrf::origin_check))
        .layer(cors)
        .layer(sec("x-content-type-options", "nosniff"))
        .layer(sec("x-frame-options", "DENY"))
        .layer(sec("referrer-policy", "no-referrer"))
        .layer(sec("strict-transport-security", "max-age=31536000; includeSubDomains"))
        .layer(sec("content-security-policy", "default-src 'none'; frame-ancestors 'none'"))
        .layer(sec("cache-control", "no-store"))
        .layer(CompressionLayer::new())
        // Only bounds time-to-first-byte of the response; SSE bodies keep streaming.
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(60)))
        .layer(TraceLayer::new_for_http())
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
        .with_state(st.clone())
}

async fn readyz(State(st): State<AppState>) -> Result<Json<Value>, StatusCode> {
    sqlx::query("SELECT 1").execute(&st.db).await.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut conn = st.redis.clone();
    let pong: redis::RedisResult<String> = redis::cmd("PING").query_async(&mut conn).await;
    pong.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(json!({ "status": "ready" })))
}

async fn serve(st: AppState) -> Result<()> {
    st.hub.spawn_listener(st.redis_client.clone(), st.shutdown.clone());
    let app = build_router(&st);
    let listener = tokio::net::TcpListener::bind(st.cfg.bind_addr).await.context("bind")?;
    tracing::info!(addr = %st.cfg.bind_addr, "listening");
    let shutdown = st.shutdown.clone();
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move { shutdown.cancelled().await })
        .await
        .context("server")?;
    Ok(())
}