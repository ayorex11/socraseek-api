use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    error::{AppError, AppResult},
    middleware::auth::AuthUser,
    state::AppState,
    util::security::verify_bachs_signature,
};
use secrecy::ExposeSecret;

use super::{models::*, repository as repo, service};

pub async fn initialize(
    State(st): State<AppState>,
    user: AuthUser,
    Json(req): Json<InitReq>,
) -> AppResult<Json<InitResp>> {
    Ok(Json(service::initialize(&st, &user, req.product).await?))
}

pub async fn verify(
    State(st): State<AppState>,
    user: AuthUser,
    Path(reference): Path<String>,
) -> AppResult<Json<Value>> {
    if reference.len() > 100 {
        return Err(AppError::BadRequest("invalid reference".into()));
    }
    let (status, outcome) = service::verify_for_user(&st, &user, &reference).await?;
    Ok(Json(json!({ "status": status, "outcome": outcome })))
}

pub async fn history(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<Vec<TransactionDto>>> {
    Ok(Json(repo::list_for_user(&st.db, user.id).await?))
}

#[derive(Deserialize)]
struct WebhookEvent {
    #[serde(rename = "type")]
    kind: String,
    data: WebhookData,
}

#[derive(Deserialize)]
struct WebhookData {
    checkout_id: Option<String>,
    status: Option<String>,
    payment_status: Option<String>,
    amount: Option<String>,
    currency: Option<String>,
    reference: Option<String>,
    metadata: Option<Value>,
    charge: Option<WebhookCharge>,
}

#[derive(Deserialize)]
struct WebhookCharge {
    status: Option<String>,
    amount: Option<String>,
    currency: Option<String>,
}

/// Bachs webhook. The signature covers `"{timestamp}.{raw_body}"`, so we take `Bytes` and only
/// parse JSON after it verifies. Headers/bodies are never logged. Answers 200 for anything that
/// is authentic but needs no action (duplicates, unknown references, other event types) so Bachs
/// stops retrying; transient failures return 5xx so Bachs retries (up to 5 times).
pub async fn webhook(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, AppError> {
    let Some(secret) = st.cfg.bachs_webhook_secret.as_ref() else {
        return Err(AppError::Unauthorized);
    };
    let sig = headers
        .get("x-bachs-signature-v2")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let now = chrono::Utc::now().timestamp();
    if !verify_bachs_signature(secret.expose_secret(), &body, sig, now, 300) {
        metrics::counter!("bachs_webhook_bad_signature_total").increment(1);
        return Err(AppError::Unauthorized);
    }
    let Ok(ev) = serde_json::from_slice::<WebhookEvent>(&body) else {
        return Ok(StatusCode::OK);
    };
    let d = ev.data;
    if ev.kind == "collection.succeeded" {
        // Bachs' own fulfilment signal. `status` is UPPERCASE: only SUCCEEDED (full amount
        // collected) grants access. ACCEPTED / OVERPAID are routed to manual review by
        // presenting an impossible amount, which `fulfill` records as "rejected" + audit.
        let key = d.reference.clone().or(d.checkout_id.clone()).unwrap_or_default();
        if key.is_empty() {
            return Ok(StatusCode::OK); // e.g. a virtual-account deposit: no order to fulfil
        }
        let Some(txn) = repo::find_by_reference_or_checkout(&st.db, &key).await? else {
            return Ok(StatusCode::OK);
        };
        let full = d.status.as_deref().map(|s| s.eq_ignore_ascii_case("succeeded")).unwrap_or(false);
        let evidence = PaymentEvidence {
            reference: txn.reference,
            status: "success".into(),
            amount_kobo: if full {
                d.amount.as_deref().and_then(crate::infra::bachs::decimal_to_minor).unwrap_or(-1)
            } else {
                -1
            },
            currency: d.currency.clone().unwrap_or_default().to_ascii_uppercase(),
        };
        return match service::fulfill(&st, &evidence).await {
            Ok(_) | Err(AppError::NotFound) => Ok(StatusCode::OK),
            Err(e) => Err(e),
        };
    }
    if ev.kind != "checkout.completed" && ev.kind != "checkout.expired" {
        return Ok(StatusCode::OK);
    }
    let reference = d
        .reference
        .clone()
        .or_else(|| {
            d.metadata
                .as_ref()
                .and_then(|m| m.get("reference"))
                .and_then(|r| r.as_str())
                .map(String::from)
        })
        .unwrap_or_default();
    if reference.is_empty() {
        return Ok(StatusCode::OK);
    }
    let status = if ev.kind == "checkout.expired" { "expired" } else { d.status.as_deref().unwrap_or("completed") };
    let evidence = service::evidence_from_checkout(
        reference,
        status,
        d.payment_status.as_deref(),
        d.amount.as_deref(),
        d.currency.as_deref(),
        d.charge.as_ref().and_then(|c| c.status.as_deref()),
        d.charge.as_ref().and_then(|c| c.amount.as_deref()),
        d.charge.as_ref().and_then(|c| c.currency.as_deref()),
    );
    match service::fulfill(&st, &evidence).await {
        Ok(_) | Err(AppError::NotFound) => Ok(StatusCode::OK),
        Err(e) => Err(e),
    }
}
