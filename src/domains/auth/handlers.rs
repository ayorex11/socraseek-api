use std::net::SocketAddr;

use axum::{
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, StatusCode},
    response::{AppendHeaders, IntoResponse},
    Json,
};

use crate::{
    error::AppResult,
    extract::ValidatedJson,
    middleware::auth::AuthUser,
    state::AppState,
    util::ip::client_ip,
};

use super::{
    models::*,
    service::{self, ClientCtx},
    tokens::{clear_auth_cookies, read_cookie, set_auth_cookies, REFRESH_COOKIE},
};

fn ctx<'a>(st: &AppState, headers: &'a HeaderMap, peer: SocketAddr) -> ClientCtx<'a> {
    ClientCtx {
        ip: client_ip(headers, Some(peer), st.cfg.trusted_proxy_hops),
        fingerprint: headers
            .get("x-device-fingerprint")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty() && s.len() <= 128),
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|s| if s.len() > 300 { &s[..300] } else { s }),
    }
}

fn ack(message: &'static str) -> Json<MessageResp> {
    Json(MessageResp { message })
}

pub async fn register(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ValidatedJson(req): ValidatedJson<RegisterReq>,
) -> AppResult<impl IntoResponse> {
    service::register(&st, req, &ctx(&st, &headers, peer)).await?;
    Ok((
        StatusCode::ACCEPTED,
        ack("If this email can be registered, a verification link is on its way."),
    ))
}

pub async fn login(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ValidatedJson(req): ValidatedJson<LoginReq>,
) -> AppResult<impl IntoResponse> {
    let (user, session) =
        service::login(&st, &req.identifier, req.password, &ctx(&st, &headers, peer)).await?;
    Ok((
        AppendHeaders(set_auth_cookies(&st.cfg, &session.access, &session.refresh)),
        Json(SessionResp { user: UserDto::from(&user), is_new_user: false }),
    ))
}

pub async fn google(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ValidatedJson(req): ValidatedJson<GoogleReq>,
) -> AppResult<impl IntoResponse> {
    let (user, session, is_new) =
        service::google_login(&st, &req.credential, &ctx(&st, &headers, peer)).await?;
    Ok((
        AppendHeaders(set_auth_cookies(&st.cfg, &session.access, &session.refresh)),
        Json(SessionResp { user: UserDto::from(&user), is_new_user: is_new }),
    ))
}

pub async fn refresh(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> AppResult<impl IntoResponse> {
    let raw = read_cookie(&headers, REFRESH_COOKIE).ok_or(crate::error::AppError::Unauthorized)?;
    let c = ctx(&st, &headers, peer);
    match service::refresh(&st, &raw, c.user_agent).await {
        Ok((user, session)) => Ok((
            AppendHeaders(set_auth_cookies(&st.cfg, &session.access, &session.refresh)),
            Json(SessionResp { user: UserDto::from(&user), is_new_user: false }),
        )
            .into_response()),
        Err(e) => {
            // A dead refresh token should also clear the browser's cookies.
            let mut resp = e.into_response();
            for (k, v) in clear_auth_cookies(&st.cfg) {
                resp.headers_mut().append(k, v);
            }
            Ok(resp)
        }
    }
}

pub async fn logout(State(st): State<AppState>, headers: HeaderMap) -> AppResult<impl IntoResponse> {
    let raw = read_cookie(&headers, REFRESH_COOKIE);
    service::logout(&st, raw.as_deref()).await?;
    Ok((AppendHeaders(clear_auth_cookies(&st.cfg)), ack("signed out")))
}

pub async fn logout_all(State(st): State<AppState>, user: AuthUser) -> AppResult<impl IntoResponse> {
    service::logout_all(&st, &user).await?;
    Ok((AppendHeaders(clear_auth_cookies(&st.cfg)), ack("signed out of all devices")))
}

pub async fn me(user: AuthUser) -> Json<UserDto> {
    Json(UserDto::from(&user.0))
}

pub async fn verify_email(
    State(st): State<AppState>,
    ValidatedJson(req): ValidatedJson<TokenReq>,
) -> AppResult<Json<MessageResp>> {
    service::verify_email(&st, &req.token).await?;
    Ok(ack("email verified"))
}

pub async fn resend_verification(
    State(st): State<AppState>,
    ValidatedJson(req): ValidatedJson<EmailReq>,
) -> AppResult<impl IntoResponse> {
    service::resend_verification(&st, &req.email).await?;
    Ok((StatusCode::ACCEPTED, ack("If that account exists and is unverified, a new link is on its way.")))
}

pub async fn forgot_password(
    State(st): State<AppState>,
    ValidatedJson(req): ValidatedJson<EmailReq>,
) -> AppResult<impl IntoResponse> {
    service::forgot_password(&st, &req.email).await?;
    Ok((StatusCode::ACCEPTED, ack("If that account exists, a reset link is on its way.")))
}

pub async fn reset_password(
    State(st): State<AppState>,
    ValidatedJson(req): ValidatedJson<ResetPasswordReq>,
) -> AppResult<Json<MessageResp>> {
    service::reset_password(&st, &req.token, req.new_password).await?;
    Ok(ack("password updated; please sign in"))
}

pub async fn change_password(
    State(st): State<AppState>,
    user: AuthUser,
    ValidatedJson(req): ValidatedJson<ChangePasswordReq>,
) -> AppResult<impl IntoResponse> {
    service::change_password(&st, &user, req.current_password, req.new_password).await?;
    Ok((AppendHeaders(clear_auth_cookies(&st.cfg)), ack("password changed; please sign in again")))
}
