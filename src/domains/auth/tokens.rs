//! Access-token JWTs and auth cookies.
//!
//! Access token: short-lived JWT (HS256) in an HttpOnly cookie (or `Authorization: Bearer`).
//! Refresh token: opaque random value, stored only as a SHA-256 hash, rotated on every use,
//! scoped by cookie path to the auth routes. Both cookies are `SameSite=Lax` and `Secure`.

use axum::http::{header, HeaderMap, HeaderValue};
use chrono::Utc;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{config::Config, error::AppError};

use super::models::User;

pub const ACCESS_COOKIE: &str = "sx_at";
pub const REFRESH_COOKIE: &str = "sx_rt";
pub const REFRESH_COOKIE_PATH: &str = "/api/v1/auth";

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: Uuid,
    /// token_version at issue time
    pub tv: i32,
    pub iat: i64,
    pub exp: i64,
    pub typ: String,
}

pub fn issue_access(cfg: &Config, user: &User) -> Result<String, AppError> {
    let now = Utc::now().timestamp();
    let claims = Claims {
        sub: user.id,
        tv: user.token_version,
        iat: now,
        exp: now + cfg.access_ttl_secs,
        typ: "access".into(),
    };
    encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(cfg.jwt_secret.expose_secret().as_bytes()),
    )
    .map_err(|e| AppError::internal(e))
}

pub fn decode_access(cfg: &Config, token: &str) -> Result<Claims, AppError> {
    let mut v = Validation::new(Algorithm::HS256);
    v.set_required_spec_claims(&["exp", "sub"]);
    v.leeway = 5;
    let data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(cfg.jwt_secret.expose_secret().as_bytes()),
        &v,
    )?;
    if data.claims.typ != "access" {
        return Err(AppError::Unauthorized);
    }
    Ok(data.claims)
}

pub fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

pub fn bearer_or_cookie_token(headers: &HeaderMap) -> Option<String> {
    if let Some(h) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(t) = h.strip_prefix("Bearer ") {
            return Some(t.trim().to_string());
        }
    }
    read_cookie(headers, ACCESS_COOKIE)
}

fn cookie(cfg: &Config, name: &str, value: &str, path: &str, max_age: i64) -> HeaderValue {
    let mut c = format!("{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite=Lax");
    if cfg.cookie_secure {
        c.push_str("; Secure");
    }
    if let Some(d) = &cfg.cookie_domain {
        c.push_str(&format!("; Domain={d}"));
    }
    // Values are base64url / JWT characters only, so this cannot fail.
    HeaderValue::from_str(&c).unwrap_or_else(|_| HeaderValue::from_static(""))
}

pub fn set_auth_cookies(cfg: &Config, access: &str, refresh: &str) -> [(header::HeaderName, HeaderValue); 2] {
    [
        (header::SET_COOKIE, cookie(cfg, ACCESS_COOKIE, access, "/", cfg.access_ttl_secs)),
        (
            header::SET_COOKIE,
            cookie(cfg, REFRESH_COOKIE, refresh, REFRESH_COOKIE_PATH, cfg.refresh_ttl_secs),
        ),
    ]
}

pub fn clear_auth_cookies(cfg: &Config) -> [(header::HeaderName, HeaderValue); 2] {
    [
        (header::SET_COOKIE, cookie(cfg, ACCESS_COOKIE, "", "/", 0)),
        (header::SET_COOKIE, cookie(cfg, REFRESH_COOKIE, "", REFRESH_COOKIE_PATH, 0)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; sx_at=tok; b=2"));
        assert_eq!(read_cookie(&h, "sx_at").as_deref(), Some("tok"));
        assert_eq!(read_cookie(&h, "nope"), None);
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer xyz"));
        assert_eq!(bearer_or_cookie_token(&h).as_deref(), Some("xyz"));
    }
}
