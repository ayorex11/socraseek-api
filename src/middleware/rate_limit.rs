//! Redis-backed rate limiting (works across all API instances).
//!
//! Fixed-window counters via one atomic Lua script (INCR + EXPIRE + TTL). Trade-off: a fixed
//! window allows up to 2x the limit across a window boundary, in exchange for O(1) memory and a
//! single round trip; for abuse prevention on expensive endpoints that is acceptable. If Redis is
//! unreachable we fail OPEN (and log) so a Redis blip doesn't take the whole site down.

use std::net::SocketAddr;

use axum::{
    extract::{ConnectInfo, Request, State},
    middleware::Next,
    response::Response,
};

use crate::{
    domains::auth::tokens::{bearer_or_cookie_token, decode_access},
    error::AppError,
    state::AppState,
    util::ip::client_ip,
};

#[derive(Clone, Copy)]
pub enum Scope {
    /// Key on the client IP only (auth endpoints, unauthenticated traffic).
    Ip,
    /// Key on the user id when a valid access token is present, else the IP.
    UserOrIp,
}

#[derive(Clone, Copy)]
pub struct Limit {
    pub name: &'static str,
    pub max: u32,
    pub window_secs: u64,
    pub scope: Scope,
}

const SCRIPT: &str = r#"
local c = redis.call('INCR', KEYS[1])
if c == 1 then redis.call('EXPIRE', KEYS[1], ARGV[1]) end
local ttl = redis.call('TTL', KEYS[1])
return {c, ttl}
"#;

pub async fn rate_limit(
    State((st, limit)): State<(AppState, Limit)>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let ip = client_ip(req.headers(), Some(peer), st.cfg.trusted_proxy_hops);

    let who = match limit.scope {
        Scope::Ip => format!("ip:{ip}"),
        Scope::UserOrIp => bearer_or_cookie_token(req.headers())
            .and_then(|t| decode_access(&st.cfg, &t).ok())
            .map(|c| format!("u:{}", c.sub))
            .unwrap_or_else(|| format!("ip:{ip}")),
    };
    let key = format!("rl:{}:{}", limit.name, who);

    let mut conn = st.redis.clone();
    let res: redis::RedisResult<(i64, i64)> = redis::Script::new(SCRIPT)
        .key(&key)
        .arg(limit.window_secs)
        .invoke_async(&mut conn)
        .await;

    match res {
        Ok((count, ttl)) if count > i64::from(limit.max) => {
            metrics::counter!("rate_limited_total", "limit" => limit.name).increment(1);
            Err(AppError::TooManyRequests {
                retry_after_secs: ttl.max(1) as u64,
            })
        }
        Ok(_) => Ok(next.run(req).await),
        Err(e) => {
            tracing::error!(error = %e, limit = limit.name, "rate limiter unavailable; failing open");
            Ok(next.run(req).await)
        }
    }
}
