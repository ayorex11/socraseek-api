use axum::{
    extract::DefaultBodyLimit,
    middleware::from_fn_with_state,
    routing::{get, patch, post},
    Router,
};

use crate::{
    middleware::rate_limit::{rate_limit, Limit, Scope},
    state::AppState,
};

use super::handlers as h;

pub fn router(st: &AppState) -> Router<AppState> {
    let upload_limit = |name: &'static str, max: u32, window: u64| {
        from_fn_with_state(
            (st.clone(), Limit { name, max, window_secs: window, scope: Scope::UserOrIp }),
            rate_limit,
        )
    };
    // Room for two files plus multipart overhead; each file is also capped individually.
    let body_cap = st.cfg.max_upload_bytes * 2 + 1024 * 1024;

    Router::new()
        .route(
            "/",
            post(h::create)
                .layer(DefaultBodyLimit::max(body_cap))
                .route_layer(upload_limit("upload_burst", 5, 60))
                .route_layer(upload_limit("upload_hour", 30, 3600))
                .get(h::list),
        )
        .route("/events", get(h::events_all))
        .route("/{id}", get(h::get).delete(h::delete))
        .route("/{id}/events", get(h::events_one))
        .route("/{id}/visibility", patch(h::set_visibility))
}
