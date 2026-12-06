use axum::{routing::get, Json, Router};
use serde_json::{json, Value};

use crate::{
    domains::payments::models::{Product, SUBSCRIPTION_DAYS},
    state::AppState,
};

async fn plans() -> Json<Value> {
    Json(json!({
        "currency": "NGN",
        "plans": [
            { "id": "free", "name": "Free", "price_kobo": 0, "generations": crate::domains::auth::models::FREE_GENERATION_LIMIT },
            { "id": "student", "name": "Student", "price_kobo": Product::Student.amount_minor(), "days": SUBSCRIPTION_DAYS, "requires": "school email" },
            { "id": "premium", "name": "Premium", "price_kobo": Product::Premium.amount_minor(), "days": SUBSCRIPTION_DAYS },
            { "id": "credit", "name": "Premium credit", "price_kobo": Product::Credit.amount_minor(), "documents": 1 },
        ]
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(plans))
}
