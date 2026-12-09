//! Strongly typed configuration, read once from the environment at start-up.
//! Secrets are wrapped in `SecretString` so they cannot leak through `Debug`/logs.

use anyhow::{anyhow, Context, Result};
use secrecy::SecretString;
use std::net::SocketAddr;

#[derive(Clone)]
pub struct Config {
    pub bind_addr: SocketAddr,
    pub metrics_addr: SocketAddr,
    pub database_url: SecretString,
    pub db_max_connections: u32,
    pub db_acquire_timeout_secs: u64,
    pub redis_timeout_secs: u64,
    pub redis_url: SecretString,

    pub jwt_secret: SecretString,
    pub access_ttl_secs: i64,
    pub refresh_ttl_secs: i64,

    pub frontend_url: String,
    pub allowed_origins: Vec<String>,
    /// e.g. ".socraseek.com" so cookies work across www./api. subdomains.
    pub cookie_domain: Option<String>,
    pub cookie_secure: bool,
    /// Number of reverse proxies in front of us (Caddy = 1). Used to pick the real
    /// client IP out of X-Forwarded-For without trusting client-supplied entries.
    pub trusted_proxy_hops: usize,

    pub s3_endpoint: String,
    pub s3_region: String,
    pub s3_bucket: String,
    pub s3_access_key: SecretString,
    pub s3_secret_key: SecretString,

    pub gemini_api_key: SecretString,
    pub gemini_model: String,
    /// Optional second model used when the main one is overloaded or out of quota.
    pub gemini_fallback_model: Option<String>,
    /// Overridable so integration tests can point at a mock server.
    pub gemini_base_url: String,
    pub ocr_api_key: Option<SecretString>,

    pub bachs_api_key: Option<SecretString>,
    pub bachs_webhook_secret: Option<SecretString>,
    pub bachs_base_url: Option<String>,
    /// Where Bachs sends the buyer after paying. Defaults to FRONTEND_URL.
    pub bachs_return_url: Option<String>,
    pub brevo_api_key: Option<SecretString>,
    pub email_from: String,
    pub email_from_name: String,
    pub google_client_id: Option<String>,

    pub max_upload_bytes: usize,
    pub max_concurrent_uploads: usize,
    pub worker_concurrency: usize,
    /// Parallel LLM calls per document (chunks of one document are written concurrently).
    pub gemini_concurrency: usize,
    /// Re-enqueue every queued/processing document at start-up. For a single instance on a host
    /// whose queue does not survive restarts (e.g. a free in-memory Redis).
    pub recover_on_boot: bool,
}

fn var(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| anyhow!("missing required environment variable {name}"))
}

fn var_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn opt(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T>
where
    T::Err: std::fmt::Display,
{
    match std::env::var(name) {
        Ok(v) => v
            .parse::<T>()
            .map_err(|e| anyhow!("invalid value for {name}: {e}")),
        Err(_) => Ok(default),
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let jwt_secret = var("JWT_SECRET")?;
        if jwt_secret.len() < 32 {
            return Err(anyhow!("JWT_SECRET must be at least 32 characters"));
        }
        let frontend_url = var_or("FRONTEND_URL", "http://localhost:5173");
        let allowed_origins = var_or("ALLOWED_ORIGINS", &frontend_url)
            .split(',')
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .collect();

        Ok(Self {
            // Platforms like Render/Heroku tell the app which port to use through PORT.
            bind_addr: var_or(
                "BIND_ADDR",
                &opt("PORT").map(|p| format!("0.0.0.0:{p}")).unwrap_or_else(|| "0.0.0.0:8080".into()),
            )
                .parse()
                .context("BIND_ADDR")?,
            metrics_addr: var_or("METRICS_ADDR", "127.0.0.1:9100")
                .parse()
                .context("METRICS_ADDR")?,
            database_url: var("DATABASE_URL")?.into(),
            db_max_connections: parse("DB_MAX_CONNECTIONS", 20)?,
            db_acquire_timeout_secs: parse("DB_ACQUIRE_TIMEOUT_SECS", 30)?,
            redis_timeout_secs: parse("REDIS_TIMEOUT_SECS", 10)?,
            redis_url: var("REDIS_URL")?.into(),

            jwt_secret: jwt_secret.into(),
            access_ttl_secs: parse("ACCESS_TTL_SECS", 15 * 60)?,
            refresh_ttl_secs: parse("REFRESH_TTL_SECS", 30 * 24 * 3600)?,

            frontend_url: frontend_url.trim_end_matches('/').to_string(),
            allowed_origins,
            cookie_domain: opt("COOKIE_DOMAIN"),
            cookie_secure: parse("COOKIE_SECURE", true)?,
            trusted_proxy_hops: parse("TRUSTED_PROXY_HOPS", 1)?,

            s3_endpoint: {
                // Be forgiving: providers display the endpoint without a scheme.
                let e = var("S3_ENDPOINT")?;
                let e = e.trim().trim_end_matches('/').to_string();
                if e.contains("://") { e } else { format!("https://{e}") }
            },
            s3_region: var_or("S3_REGION", "auto"),
            s3_bucket: var("S3_BUCKET")?,
            s3_access_key: var("S3_ACCESS_KEY")?.into(),
            s3_secret_key: var("S3_SECRET_KEY")?.into(),

            gemini_api_key: var("GEMINI_API_KEY")?.into(),
            gemini_model: var_or("GEMINI_MODEL", "gemini-2.5-flash"),
            gemini_fallback_model: std::env::var("GEMINI_FALLBACK_MODEL").ok().filter(|v| !v.trim().is_empty()),
            gemini_base_url: var_or("GEMINI_BASE_URL", "https://generativelanguage.googleapis.com/v1beta/models")
                .trim_end_matches('/')
                .to_string(),
            ocr_api_key: opt("OCR_API_KEY").map(Into::into),

            bachs_api_key: opt("BACHS_API_KEY").map(Into::into),
            bachs_webhook_secret: opt("BACHS_WEBHOOK_SECRET").map(Into::into),
            bachs_base_url: opt("BACHS_BASE_URL"),
            bachs_return_url: opt("BACHS_RETURN_URL"),
            brevo_api_key: opt("BREVO_API_KEY").map(Into::into),
            email_from: var_or("EMAIL_FROM", "noreply@socraseek.com"),
            email_from_name: var_or("EMAIL_FROM_NAME", "SocraSeek"),
            google_client_id: opt("GOOGLE_CLIENT_ID"),

            max_upload_bytes: parse("MAX_UPLOAD_BYTES", 10 * 1024 * 1024)?,
            max_concurrent_uploads: parse("MAX_CONCURRENT_UPLOADS", 8)?,
            worker_concurrency: parse("WORKER_CONCURRENCY", 2)?,
            gemini_concurrency: parse("GEMINI_CONCURRENCY", 3usize)?.max(1),
            recover_on_boot: parse("RECOVER_ON_BOOT", false)?,
        })
    }
}