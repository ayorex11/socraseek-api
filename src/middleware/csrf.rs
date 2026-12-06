//! CSRF defence for cookie-authenticated requests.
//!
//! Cookies are `SameSite=Lax` (the frontend and API share a registrable domain), which already
//! blocks cross-site POSTs in modern browsers. This is the second layer: any state-changing
//! request that carries our auth cookies must also carry an `Origin` (or `Referer`) from the
//! allow-list. Bearer-token and cookie-less requests (e.g. the Bachs webhook) are unaffected.

use axum::{
    extract::{Request, State},
    http::{header, Method},
    middleware::Next,
    response::Response,
};

use crate::{
    domains::auth::tokens::{ACCESS_COOKIE, REFRESH_COOKIE},
    error::AppError,
    state::AppState,
};

pub async fn origin_check(
    State(st): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let unsafe_method = !matches!(
        *req.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    if unsafe_method {
        let has_auth_cookie = req
            .headers()
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .map(|c| c.contains(ACCESS_COOKIE) || c.contains(REFRESH_COOKIE))
            .unwrap_or(false);

        if has_auth_cookie {
            let origin = req
                .headers()
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
                .or_else(|| {
                    // Fall back to the Referer's origin.
                    req.headers()
                        .get(header::REFERER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(origin_of)
                });
            let ok = origin
                .as_ref()
                .map(|o| st.cfg.allowed_origins.iter().any(|a| a == o.trim_end_matches('/')))
                .unwrap_or(false);
            if !ok {
                tracing::warn!(
                    origin = ?origin,
                    allowed = ?st.cfg.allowed_origins,
                    "cross-site request blocked: set ALLOWED_ORIGINS to the exact frontend origin"
                );
                return Err(AppError::Forbidden("cross-site request blocked".into()));
            }
        }
    }
    Ok(next.run(req).await)
}

fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split('/').next()?;
    Some(format!("{scheme}://{host}"))
}

#[cfg(test)]
mod tests {
    use super::origin_of;

    #[test]
    fn referer_to_origin() {
        assert_eq!(
            origin_of("https://www.socraseek.com/pricing?x=1").as_deref(),
            Some("https://www.socraseek.com")
        );
        assert_eq!(origin_of("garbage"), None);
    }
}