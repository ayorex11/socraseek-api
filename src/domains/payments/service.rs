use serde_json::json;
use uuid::Uuid;

use crate::infra::email_template::Email;
use crate::{
    domains::auth::{models::User, repository as users},
    error::{AppError, AppResult},
    state::AppState,
    workers::jobs::enqueue_branded,
};

use super::{models::*, repository as repo};

pub async fn initialize(st: &AppState, user: &User, product: Product) -> AppResult<InitResp> {
    // Fail BEFORE the user is charged. (Django charged first and denied access afterwards.)
    if product == Product::Student && !is_student_email(&user.email) {
        return Err(AppError::Forbidden(
            "the student plan needs a verified school email (for example name@school.edu.ng)".into(),
        ));
    }
    if !user.email_verified {
        return Err(AppError::Forbidden("verify your email before paying".into()));
    }

    if let Some(t) = repo::recent_pending(&st.db, user.id, product.as_db()).await? {
        if let (Some(url), Some(code)) = (t.authorization_url, t.access_code) {
            return Ok(InitResp { authorization_url: url, access_code: code, reference: t.reference });
        }
    }

    let reference = format!("SX_{}", Uuid::new_v4().simple());
    let base = st.cfg.bachs_return_url.as_deref().unwrap_or(&st.cfg.frontend_url);
    let success = format!("{base}/payment/success");
    let cancel = format!("{base}/pricing");
    // Bachs refuses localhost return URLs. In local dev we omit them; the buyer then returns to
    // /payment/success?reference=... by hand (the reference is logged below).
    let is_local = base.contains("://localhost") || base.contains("://127.0.0.1");
    let urls = if is_local { None } else { Some((success.as_str(), cancel.as_str())) };
    // Bachs appends `?checkout_id=...` to the success URL; the reference is looked up from it.
    let init = st
        .bachs
        .create_checkout(&user.email, product.amount_minor(), &reference, urls)
        .await?;
    tracing::info!(%reference, checkout_id = %init.checkout_id, return_urls = !is_local, "checkout created");
    repo::insert_pending(
        &st.db,
        user.id,
        &reference,
        product.as_db(),
        product.amount_minor(),
        &init.checkout_url,
        &init.checkout_id,
    )
    .await?;
    Ok(InitResp {
        authorization_url: init.checkout_url,
        access_code: init.checkout_id,
        reference,
    })
}

/// The single place money turns into entitlements. Called by the signed webhook AND by the
/// authenticated verify endpoint; both are therefore idempotent and safe to race.
pub async fn fulfill(st: &AppState, ev: &PaymentEvidence) -> AppResult<Outcome> {
    let mut tx = st.db.begin().await?;
    let Some(txn) = repo::lock_by_reference(&mut tx, &ev.reference).await? else {
        return Err(AppError::NotFound);
    };

    // Duplicate delivery: already handled, nothing to do (webhook must still answer 200).
    if txn.status != "pending" {
        return Ok(Outcome::AlreadyProcessed);
    }

    if ev.status != "success" {
        if ev.status == "failed" || ev.status == "abandoned" || ev.status == "reversed" {
            repo::set_status(&mut *tx, txn.id, "failed", Some(&ev.status)).await?;
            tx.commit().await?;
        }
        return Ok(Outcome::NotSuccessful);
    }

    let Some(product) = Product::from_db(&txn.product) else {
        return Err(AppError::internal("transaction has an unknown product"));
    };
    let user = users::find_by_id(&mut *tx, txn.user_id).await?.ok_or(AppError::NotFound)?;

    // Never trust the payload's amount or currency over what *we* asked Bachs to charge.
    let mut reject: Option<String> = None;
    if ev.currency != txn.currency {
        reject = Some(format!("currency mismatch: got {}", ev.currency));
    } else if ev.amount_kobo != txn.amount_kobo {
        reject = Some(format!("amount mismatch: expected {} got {}", txn.amount_kobo, ev.amount_kobo));
    } else if product == Product::Student && !is_student_email(&user.email) {
        reject = Some("student plan on a non-student email".into());
    }
    if let Some(reason) = reject {
        repo::set_status(&mut *tx, txn.id, "rejected", Some(&reason)).await?;
        // Money was taken but nothing granted: this needs a human (refund) and must be visible.
        repo::audit(
            &mut *tx,
            Some(user.id),
            "payment_rejected_needs_review",
            json!({ "reference": txn.reference, "reason": reason, "paid_kobo": ev.amount_kobo }),
        )
        .await?;
        tx.commit().await?;
        tracing::error!(reference = %txn.reference, %reason, "payment rejected; manual review/refund required");
        return Ok(Outcome::Rejected);
    }

    match product {
        Product::Student => repo::grant_subscription(&mut tx, user.id, "student", SUBSCRIPTION_DAYS).await?,
        Product::Premium => repo::grant_subscription(&mut tx, user.id, "premium", SUBSCRIPTION_DAYS).await?,
        Product::Credit => repo::grant_credit(&mut tx, user.id).await?,
    }
    repo::set_status(&mut *tx, txn.id, "succeeded", None).await?;
    repo::audit(
        &mut *tx,
        Some(user.id),
        "payment_succeeded",
        json!({ "reference": txn.reference, "product": txn.product, "amount_kobo": txn.amount_kobo }),
    )
    .await?;
    tx.commit().await?;

    metrics::counter!("payments_fulfilled_total", "product" => product.as_db()).increment(1);
    let what = match product {
        Product::Credit => "1 premium document credit".to_string(),
        p => format!("your {} plan ({} days)", p.as_db(), SUBSCRIPTION_DAYS),
    };
    enqueue_branded(
        st,
        &user.email,
        "Payment received - SocraSeek",
        &Email {
            preheader: "Your purchase is confirmed.".into(),
            heading: "Payment received".into(),
            paragraphs: vec![format!("Thank you! We received your payment and added {what} to your account.")],
            details: vec![("Reference".into(), txn.reference.clone())],
            button: Some(("Start studying".into(), format!("{}/dashboard", st.cfg.frontend_url))),
            footnote: Some("Keep this email as your receipt. Questions? Just reply to it.".into()),
        },
    )
    .await;
    Ok(Outcome::Fulfilled)
}

/// Maps a Bachs checkout (webhook `data` or a retrieved session) to our evidence.
/// "success" only when money really moved: payment paid/succeeded AND the charge, if present,
/// succeeded. The amount and currency come from the charge when present, else the checkout.
pub fn evidence_from_checkout(
    reference: String,
    status: &str,
    payment_status: Option<&str>,
    amount: Option<&str>,
    currency: Option<&str>,
    charge_status: Option<&str>,
    charge_amount: Option<&str>,
    charge_currency: Option<&str>,
) -> PaymentEvidence {
    let paid = matches!(payment_status, Some("paid") | Some("succeeded"))
        && charge_status.map(|c| c == "succeeded").unwrap_or(true);
    let ev_status = if paid {
        "success"
    } else if matches!(status, "expired" | "cancelled") || matches!(payment_status, Some("failed") | Some("canceled")) {
        "abandoned"
    } else {
        "pending"
    };
    let amt = charge_amount.or(amount).and_then(crate::infra::bachs::decimal_to_minor).unwrap_or(-1);
    let cur = charge_currency.or(currency).unwrap_or("").to_ascii_uppercase();
    PaymentEvidence { reference, status: ev_status.into(), amount_kobo: amt, currency: cur }
}

/// For the success page: asks Bachs what really happened instead of trusting the redirect.
/// `key` is our reference or the `checkout_id` Bachs appended to the redirect URL.
pub async fn verify_for_user(st: &AppState, user: &User, key: &str) -> AppResult<(String, Outcome)> {
    let txn = repo::find_by_reference_or_checkout(&st.db, key).await?.ok_or(AppError::NotFound)?;
    if txn.user_id != user.id {
        return Err(AppError::NotFound);
    }
    if txn.status != "pending" {
        return Ok((txn.status, Outcome::AlreadyProcessed));
    }
    let Some(checkout_id) = txn.access_code.clone() else {
        return Ok((txn.status, Outcome::NotSuccessful));
    };
    let s = st.bachs.retrieve(&checkout_id).await?;
    let ev = evidence_from_checkout(
        txn.reference.clone(),
        &s.status,
        s.payment_status.as_deref(),
        s.amount.as_deref(),
        s.currency.as_deref(),
        s.charge.as_ref().and_then(|c| c.status.as_deref()),
        s.charge.as_ref().and_then(|c| c.amount.as_deref()),
        s.charge.as_ref().and_then(|c| c.currency.as_deref()),
    );
    let outcome = fulfill(st, &ev).await?;
    let fresh = repo::find_by_reference(&st.db, &txn.reference).await?.ok_or(AppError::NotFound)?;
    Ok((fresh.status, outcome))
}