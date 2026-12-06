//! `AuthUser` / `AdminUser` extractors.
//!
//! Every authenticated request loads the user row (one indexed primary-key lookup). That is what
//! lets "log out everywhere", password resets and account bans take effect immediately instead of
//! waiting for a JWT to expire. Trade-off: one cheap DB read per request; if that ever matters,
//! cache `(user_id -> token_version)` in Redis with a short TTL.

use std::ops::Deref;

use axum::{extract::FromRequestParts, http::request::Parts};

use crate::{
    domains::auth::{
        models::User,
        repository,
        tokens::{bearer_or_cookie_token, decode_access},
    },
    error::AppError,
    state::AppState,
};

pub struct AuthUser(pub User);

impl Deref for AuthUser {
    type Target = User;
    fn deref(&self) -> &User {
        &self.0
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, AppError> {
        let token = bearer_or_cookie_token(&parts.headers).ok_or(AppError::Unauthorized)?;
        let claims = decode_access(&st.cfg, &token)?;
        let user = repository::find_by_id(&st.db, claims.sub)
            .await?
            .ok_or(AppError::Unauthorized)?;
        if !user.is_active || user.token_version != claims.tv {
            return Err(AppError::Unauthorized);
        }
        Ok(AuthUser(user))
    }
}

pub struct AdminUser(pub User);

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, AppError> {
        let AuthUser(user) = AuthUser::from_request_parts(parts, st).await?;
        if !user.is_admin {
            return Err(AppError::Forbidden("admin only".into()));
        }
        Ok(AdminUser(user))
    }
}
