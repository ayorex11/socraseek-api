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
    let limit = |name: &'static str, max: u32, window: u64| {
        from_fn_with_state(
            (st.clone(), Limit { name, max, window_secs: window, scope: Scope::UserOrIp }),
            rate_limit,
        )
    };
    Router::new()
        .route("/summary", get(h::summary))
        .route("/ai-quota", get(h::ai_quota))
        .route("/{doc_id}/cards", get(h::cards))
        .route("/{doc_id}/reviews", post(h::review).route_layer(limit("review_min", 120, 60)))
        .route("/{doc_id}/attempts", get(h::attempts))
        // One Gemini call per test. The real cap (per user, per day) lives in the service.
        .route("/{doc_id}/grade", post(h::grade).route_layer(limit("grade_min", 6, 60)))
        .route("/{doc_id}/export", get(h::export).route_layer(limit("export_min", 10, 60)))
        // The tutor calls the LLM on every request, so it is the tightest limit in the API.
        .route(
            "/{doc_id}/cards/{card_id}/probe",
            post(h::probe)
                .route_layer(limit("probe_min", 12, 60))
                .route_layer(limit("probe_hour", 120, 3600)),
        )
}
