use axum::{
    middleware::from_fn_with_state,
    routing::{get, post},
    Router,
};

use crate::{
    middleware::rate_limit::{rate_limit, Limit, Scope},
    state::AppState,
};

use super::handlers as h;

pub fn router(st: &AppState) -> Router<AppState> {
    let rl = |name: &'static str, max: u32, window_secs: u64| {
        from_fn_with_state(
            (st.clone(), Limit { name, max, window_secs, scope: Scope::Ip }),
            rate_limit,
        )
    };

    // Credential-guessing and e-mail-sending endpoints get tight per-IP limits.
    let strict = Router::new()
        .route("/login", post(h::login).route_layer(rl("login", 10, 60)))
        .route("/google", post(h::google).route_layer(rl("google", 20, 60)))
        .route("/register", post(h::register).route_layer(rl("register", 5, 3600)))
        .route(
            "/resend-verification",
            post(h::resend_verification).route_layer(rl("resend", 5, 3600)),
        )
        .route(
            "/password/forgot",
            post(h::forgot_password).route_layer(rl("forgot", 5, 3600)),
        )
        .route(
            "/password/reset",
            post(h::reset_password).route_layer(rl("reset", 10, 3600)),
        );

    Router::new()
        .merge(strict)
        .route("/verify-email", post(h::verify_email).route_layer(rl("verify", 20, 3600)))
        .route("/refresh", post(h::refresh).route_layer(rl("refresh", 60, 60)))
        .route("/logout", post(h::logout))
        .route("/logout-all", post(h::logout_all))
        .route("/password/change", post(h::change_password))
        .route("/me", get(h::me))
}
