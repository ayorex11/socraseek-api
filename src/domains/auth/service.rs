use std::{net::IpAddr, sync::LazyLock, time::{Duration, Instant}};

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use chrono::Utc;
use jsonwebtoken::{
    decode, decode_header,
    jwk::JwkSet,
    Algorithm, DecodingKey, Validation,
};
use rand::Rng;
use serde::Deserialize;
use tokio::sync::{OnceCell, RwLock, Semaphore};

use crate::infra::email_template::Email;
use crate::{
    error::{AppError, AppResult},
    state::AppState,
    util::security::{random_token, sha256_hex},
    workers::jobs::enqueue_branded,
};

use super::{
    models::{RegisterReq, User},
    repository::{self as repo, RefreshOutcome},
    tokens::issue_access,
};

const MAX_ACCOUNTS_PER_DEVICE: i64 = 2;
const VERIFY_TTL_HOURS: i64 = 24;
const RESET_TTL_HOURS: i64 = 1;

/// Argon2 uses ~19 MiB per hash; bound concurrency so a burst of logins cannot exhaust RAM.
static HASH_PERMITS: Semaphore = Semaphore::const_new(4);
static DUMMY_HASH: OnceCell<String> = OnceCell::const_new();

const COMMON_PASSWORDS: &[&str] = &[
    "password", "password1", "12345678", "123456789", "1234567890", "qwertyui", "qwerty123",
    "iloveyou", "11111111", "abc12345", "welcome1", "admin123",
];

pub struct Session {
    pub access: String,
    pub refresh: String,
}

pub struct ClientCtx<'a> {
    pub ip: IpAddr,
    pub fingerprint: Option<&'a str>,
    pub user_agent: Option<&'a str>,
}

// ---------------------------------------------------------------- hashing

async fn hash_password(pw: String) -> AppResult<String> {
    let _permit = HASH_PERMITS
        .acquire()
        .await
        .map_err(|e| AppError::internal(e))?;
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(pw.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| AppError::internal(format!("argon2: {e}")))
    })
    .await
    .map_err(|e| AppError::internal(e))?
}

async fn verify_password(pw: String, hash: String) -> bool {
    let Ok(_permit) = HASH_PERMITS.acquire().await else {
        return false;
    };
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .map(|parsed| Argon2::default().verify_password(pw.as_bytes(), &parsed).is_ok())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

fn check_password_policy(pw: &str, email: &str, username: &str) -> AppResult<()> {
    let lower = pw.to_lowercase();
    if lower == email.to_lowercase() || lower == username.to_lowercase() {
        return Err(AppError::BadRequest("password must not match your email or username".into()));
    }
    if COMMON_PASSWORDS.contains(&lower.as_str()) || pw.chars().all(|c| c == pw.chars().next().unwrap_or(' ')) {
        return Err(AppError::BadRequest("password is too common".into()));
    }
    Ok(())
}

// ---------------------------------------------------------------- sessions

pub async fn issue_session(st: &AppState, user: &User, user_agent: Option<&str>) -> AppResult<Session> {
    let access = issue_access(&st.cfg, user)?;
    let refresh = random_token();
    let expires = Utc::now() + chrono::Duration::seconds(st.cfg.refresh_ttl_secs);
    repo::insert_refresh(&st.db, user.id, &sha256_hex(&refresh), expires, user_agent).await?;
    Ok(Session { access, refresh })
}

/// Rotates a refresh token. Replaying an already-used token revokes *every* session of that
/// user: it means the token was copied.
pub async fn refresh(st: &AppState, raw_refresh: &str, ua: Option<&str>) -> AppResult<(User, Session)> {
    let hash = sha256_hex(raw_refresh);
    let mut tx = st.db.begin().await?;
    let outcome = repo::rotate_refresh(&mut tx, &hash).await?;
    let user_id = match outcome {
        RefreshOutcome::Rotated(uid) => uid,
        RefreshOutcome::Reused(uid) => {
            repo::revoke_all_refresh(&mut *tx, uid).await?;
            repo::bump_token_version(&mut *tx, uid).await?;
            tx.commit().await?;
            tracing::warn!(user_id = %uid, "refresh token reuse detected; all sessions revoked");
            return Err(AppError::Unauthorized);
        }
        RefreshOutcome::Invalid => return Err(AppError::Unauthorized),
    };
    let user = repo::find_by_id(&mut *tx, user_id).await?.ok_or(AppError::Unauthorized)?;
    if !user.is_active {
        return Err(AppError::Unauthorized);
    }
    let access = issue_access(&st.cfg, &user)?;
    let new_refresh = random_token();
    let expires = Utc::now() + chrono::Duration::seconds(st.cfg.refresh_ttl_secs);
    repo::insert_refresh(&mut *tx, user.id, &sha256_hex(&new_refresh), expires, ua).await?;
    tx.commit().await?;
    Ok((user, Session { access, refresh: new_refresh }))
}

pub async fn logout(st: &AppState, raw_refresh: Option<&str>) -> AppResult<()> {
    if let Some(t) = raw_refresh {
        repo::revoke_refresh(&st.db, &sha256_hex(t)).await?;
    }
    Ok(())
}

pub async fn logout_all(st: &AppState, user: &User) -> AppResult<()> {
    let mut tx = st.db.begin().await?;
    repo::revoke_all_refresh(&mut *tx, user.id).await?;
    repo::bump_token_version(&mut *tx, user.id).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------- register / verify

pub async fn register(st: &AppState, req: RegisterReq, ctx: &ClientCtx<'_>) -> AppResult<()> {
    let email = req.email.trim().to_lowercase();
    let username = req.username.trim().to_string();
    check_password_policy(&req.password, &email, &username)?;

    if let Some(fp) = ctx.fingerprint {
        if repo::accounts_for_fingerprint(&st.db, fp).await? >= MAX_ACCOUNTS_PER_DEVICE {
            return Err(AppError::BadRequest("maximum accounts reached for this device".into()));
        }
    }
    if repo::username_exists(&st.db, &username).await? {
        return Err(AppError::Conflict("username already taken".into()));
    }

    let hash = hash_password(req.password).await?;
    let inserted = repo::insert_user(
        &st.db,
        &email,
        &username,
        req.first_name.trim(),
        req.last_name.trim(),
        Some(&hash),
        false,
    )
    .await;

    let user = match inserted {
        Ok(u) => u,
        Err(sqlx::Error::Database(db)) if db.is_unique_violation() => {
            // E-mail (or a racing username) already exists. Answer exactly like a success so the
            // endpoint cannot be used to discover which addresses have accounts.
            tracing::info!("registration for existing e-mail ignored");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };

    if let Some(fp) = ctx.fingerprint {
        repo::record_fingerprint(&st.db, user.id, fp, &ctx.ip.to_string(), ctx.user_agent).await?;
    }
    send_verification(st, &user).await
}

async fn send_verification(st: &AppState, user: &User) -> AppResult<()> {
    let token = random_token();
    repo::invalidate_email_tokens(&st.db, user.id, "verify_email").await?;
    repo::insert_email_token(
        &st.db,
        user.id,
        "verify_email",
        &sha256_hex(&token),
        Utc::now() + chrono::Duration::hours(VERIFY_TTL_HOURS),
    )
    .await?;
    let link = format!("{}/verify-email?token={}", st.cfg.frontend_url, token);
    enqueue_branded(
        st,
        &user.email,
        "Verify your email - SocraSeek",
        &Email {
            preheader: "One click to activate your SocraSeek account.".into(),
            heading: format!("Welcome to SocraSeek, {}", display_name(user)),
            paragraphs: vec![
                "Confirm your email address to activate your account. Then upload your notes and let SocraSeek ask you the right questions.".into(),
            ],
            details: vec![],
            button: Some(("Verify my email".into(), link)),
            footnote: Some(format!(
                "This link expires in {VERIFY_TTL_HOURS} hours. If you didn't create an account, you can safely ignore this email."
            )),
        },
    )
    .await;
    Ok(())
}

pub async fn verify_email(st: &AppState, token: &str) -> AppResult<()> {
    let uid = repo::consume_email_token(&st.db, "verify_email", &sha256_hex(token))
        .await?
        .ok_or_else(|| AppError::BadRequest("this link is invalid or has expired".into()))?;
    repo::mark_verified(&st.db, uid).await?;
    Ok(())
}

/// Always succeeds from the caller's point of view (no account enumeration).
pub async fn resend_verification(st: &AppState, email: &str) -> AppResult<()> {
    if let Some(user) = repo::find_by_email(&st.db, email.trim()).await? {
        if !user.email_verified && user.password_hash.is_some() {
            send_verification(st, &user).await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- login

pub async fn login(
    st: &AppState,
    identifier: &str,
    password: String,
    ctx: &ClientCtx<'_>,
) -> AppResult<(User, Session)> {
    let user = repo::find_by_identifier(&st.db, identifier.trim()).await?;

    // Run a hash verification even for unknown users so response time doesn't reveal them.
    let stored = match user.as_ref().and_then(|u| u.password_hash.clone()) {
        Some(h) => h,
        None => DUMMY_HASH
            .get_or_try_init(|| hash_password("dummy-password-for-timing".to_string()))
            .await?
            .clone(),
    };
    let ok = verify_password(password, stored).await;
    let user = match (user, ok) {
        (Some(u), true) if u.password_hash.is_some() => u,
        _ => return Err(AppError::Unauthorized),
    };
    if !user.is_active {
        return Err(AppError::Forbidden("this account has been disabled".into()));
    }
    if !user.email_verified {
        return Err(AppError::Forbidden("please verify your email before signing in".into()));
    }
    after_login(st, &user, ctx).await;
    let session = issue_session(st, &user, ctx.user_agent).await?;
    Ok((user, session))
}

async fn after_login(st: &AppState, user: &User, ctx: &ClientCtx<'_>) {
    let Some(fp) = ctx.fingerprint else { return };
    match repo::record_fingerprint(&st.db, user.id, fp, &ctx.ip.to_string(), ctx.user_agent).await {
        Ok(true) if Utc::now() - user.created_at > chrono::Duration::minutes(5) => {
            enqueue_branded(
                st,
                &user.email,
                "New sign-in to your SocraSeek account",
                &Email {
                    preheader: "We noticed a sign-in from a device we haven't seen before.".into(),
                    heading: "New device sign-in".into(),
                    paragraphs: vec![format!(
                        "Hi {}, we noticed a sign-in to your account from a new device. If this was you, there is nothing to do.",
                        display_name(user)
                    )],
                    details: vec![
                        ("Time".into(), Utc::now().format("%Y-%m-%d %H:%M UTC").to_string()),
                        ("IP address".into(), ctx.ip.to_string()),
                        ("Device".into(), ctx.user_agent.unwrap_or("unknown").to_string()),
                    ],
                    button: Some((
                        "Secure my account".into(),
                        format!("{}/forgot-password", st.cfg.frontend_url),
                    )),
                    footnote: Some(
                        "If this wasn't you, reset your password using the button above, then choose \"Log out of all devices\" in your account."
                            .into(),
                    ),
                },
            )
            .await;
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "failed to record device fingerprint"),
    }
}

// ---------------------------------------------------------------- password flows

pub async fn forgot_password(st: &AppState, email: &str) -> AppResult<()> {
    if let Some(user) = repo::find_by_email(&st.db, email.trim()).await? {
        if user.is_active {
            let token = random_token();
            repo::invalidate_email_tokens(&st.db, user.id, "reset_password").await?;
            repo::insert_email_token(
                &st.db,
                user.id,
                "reset_password",
                &sha256_hex(&token),
                Utc::now() + chrono::Duration::hours(RESET_TTL_HOURS),
            )
            .await?;
            enqueue_branded(
                st,
                &user.email,
                "Reset your SocraSeek password",
                &Email {
                    preheader: "Choose a new password for your account.".into(),
                    heading: "Reset your password".into(),
                    paragraphs: vec![format!(
                        "Hi {}, use the button below to choose a new password. The link is valid for {} hour.",
                        display_name(&user),
                        RESET_TTL_HOURS
                    )],
                    details: vec![],
                    button: Some((
                        "Choose a new password".into(),
                        format!("{}/reset-password?token={}", st.cfg.frontend_url, token),
                    )),
                    footnote: Some("If you didn't request this, you can ignore this email. Your password will not change.".into()),
                },
            )
            .await;
        }
    }
    Ok(())
}

pub async fn reset_password(st: &AppState, token: &str, new_password: String) -> AppResult<()> {
    let mut tx = st.db.begin().await?;
    let uid = repo::consume_email_token(&mut *tx, "reset_password", &sha256_hex(token))
        .await?
        .ok_or_else(|| AppError::BadRequest("this link is invalid or has expired".into()))?;
    let user = repo::find_by_id(&mut *tx, uid).await?.ok_or(AppError::Unauthorized)?;
    check_password_policy(&new_password, &user.email, &user.username)?;
    let hash = hash_password(new_password).await?;
    repo::set_password_and_revoke(&mut tx, uid, &hash).await?;
    // Receiving the reset e-mail proves control of the mailbox.
    repo::mark_verified(&mut *tx, uid).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn change_password(st: &AppState, user: &User, current: String, new: String) -> AppResult<()> {
    let stored = user
        .password_hash
        .clone()
        .ok_or_else(|| AppError::BadRequest("this account signs in with Google; use password reset to set one".into()))?;
    if !verify_password(current, stored).await {
        return Err(AppError::Forbidden("current password is incorrect".into()));
    }
    check_password_policy(&new, &user.email, &user.username)?;
    let hash = hash_password(new).await?;
    let mut tx = st.db.begin().await?;
    repo::set_password_and_revoke(&mut tx, user.id, &hash).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------- Google sign-in

#[derive(Deserialize)]
struct GoogleClaims {
    email: String,
    #[serde(default)]
    email_verified: bool,
    #[serde(default)]
    given_name: String,
    #[serde(default)]
    family_name: String,
}

static GOOGLE_JWKS: LazyLock<RwLock<Option<(Instant, JwkSet)>>> = LazyLock::new(|| RwLock::new(None));

async fn google_decoding_key(st: &AppState, kid: &str) -> AppResult<DecodingKey> {
    // Cached copy first.
    if let Some((fetched, set)) = GOOGLE_JWKS.read().await.as_ref() {
        if fetched.elapsed() < Duration::from_secs(3600) {
            if let Some(jwk) = set.find(kid) {
                return DecodingKey::from_jwk(jwk).map_err(|_| AppError::Unauthorized);
            }
        }
    }
    let set: JwkSet = st
        .http
        .get("https://www.googleapis.com/oauth2/v3/certs")
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let key = set
        .find(kid)
        .ok_or(AppError::Unauthorized)
        .and_then(|jwk| DecodingKey::from_jwk(jwk).map_err(|_| AppError::Unauthorized));
    *GOOGLE_JWKS.write().await = Some((Instant::now(), set));
    key
}

pub async fn google_login(
    st: &AppState,
    credential: &str,
    ctx: &ClientCtx<'_>,
) -> AppResult<(User, Session, bool)> {
    let client_id = st
        .cfg
        .google_client_id
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("Google sign-in is not enabled".into()))?;

    let header = decode_header(credential).map_err(|_| AppError::Unauthorized)?;
    let kid = header.kid.ok_or(AppError::Unauthorized)?;
    let key = google_decoding_key(st, &kid).await?;

    let mut v = Validation::new(Algorithm::RS256);
    v.set_audience(&[client_id]);
    v.set_issuer(&["https://accounts.google.com", "accounts.google.com"]);
    let claims = decode::<GoogleClaims>(credential, &key, &v)
        .map_err(|_| AppError::Unauthorized)?
        .claims;

    // The old code never checked this: an unverified Google address must not be trusted.
    if !claims.email_verified {
        return Err(AppError::Forbidden("your Google email address is not verified".into()));
    }
    let email = claims.email.trim().to_lowercase();

    let (user, is_new) = match repo::find_by_email(&st.db, &email).await? {
        Some(u) => {
            if !u.is_active {
                return Err(AppError::Forbidden("this account has been disabled".into()));
            }
            if !u.email_verified {
                repo::adopt_unverified_for_google(&st.db, u.id).await?;
                let u = repo::find_by_id(&st.db, u.id).await?.ok_or(AppError::Unauthorized)?;
                (u, false)
            } else {
                (u, false)
            }
        }
        None => {
            if let Some(fp) = ctx.fingerprint {
                if repo::accounts_for_fingerprint(&st.db, fp).await? >= MAX_ACCOUNTS_PER_DEVICE {
                    return Err(AppError::BadRequest("maximum accounts reached for this device".into()));
                }
            }
            let base: String = email
                .split('@')
                .next()
                .unwrap_or("user")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                .take(24)
                .collect();
            let base = if base.len() < 3 { "user".to_string() } else { base };
            let mut username = base.clone();
            for _ in 0..6 {
                if !repo::username_exists(&st.db, &username).await? {
                    break;
                }
                username = format!("{base}{}", rand::thread_rng().gen_range(1000..9999));
            }
            let u = repo::insert_user(
                &st.db,
                &email,
                &username,
                &claims.given_name,
                &claims.family_name,
                None,
                true,
            )
            .await?;
            (u, true)
        }
    };

    after_login(st, &user, ctx).await;
    let session = issue_session(st, &user, ctx.user_agent).await?;
    Ok((user, session, is_new))
}

fn display_name(u: &User) -> String {
    if u.first_name.trim().is_empty() {
        u.username.clone()
    } else {
        u.first_name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_policy() {
        assert!(check_password_policy("Tr0ub4dor&3xyz", "a@b.com", "ayo").is_ok());
        assert!(check_password_policy("password1", "a@b.com", "ayo").is_err());
        assert!(check_password_policy("AYO@example.com", "ayo@example.com", "ayo").is_err());
        assert!(check_password_policy("aaaaaaaaaa", "a@b.com", "ayo").is_err());
    }
}