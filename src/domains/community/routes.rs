use axum::{routing::get, Router};

use crate::state::AppState;

use super::handlers as h;

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(h::feed))
}
