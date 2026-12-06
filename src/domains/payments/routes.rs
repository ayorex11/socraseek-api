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
    let rl = |name: &'static str, max: u32, window_secs: u64, scope| {
        from_fn_with_state((st.clone(), Limit { name, max, window_secs, scope }), rate_limit)
    };
    Router::new()
        .route("/initialize", post(h::initialize).route_layer(rl("pay_init", 10, 600, Scope::UserOrIp)))
        .route("/verify/{reference}", get(h::verify).route_layer(rl("pay_verify", 30, 600, Scope::UserOrIp)))
        .route("/history", get(h::history))
        // Signature-checked; generous per-IP cap only to blunt floods of garbage.
        .route("/webhook", post(h::webhook).route_layer(rl("pay_hook", 600, 60, Scope::Ip)))
}
