//! Bachs REST client (https://docs.bachs.io). The *server* decides the amount, never the client.
//!
//! We create a hosted checkout session with an inline NGN price, send the buyer to
//! `checkout_url`, and learn the outcome from the signed webhook or by retrieving the session.

use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

use crate::error::{AppError, AppResult};

#[derive(Clone)]
pub struct Bachs {
    http: reqwest::Client,
    key: Option<SecretString>,
    base: String,
}

#[derive(Debug, Deserialize)]
pub struct CheckoutCreated {
    pub checkout_id: String,
    pub checkout_url: String,
}

#[derive(Debug, Deserialize)]
pub struct ChargeObj {
    pub status: Option<String>,
    pub amount: Option<String>,
    pub currency: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CheckoutSession {
    pub checkout_id: String,
    pub status: String,
    pub payment_status: Option<String>,
    pub amount: Option<String>,
    pub currency: Option<String>,
    pub reference: Option<String>,
    pub charge: Option<ChargeObj>,
}

/// Sandbox keys (`sk_sandbox_`) talk to the sandbox host, live keys to production.
/// `BACHS_BASE_URL` overrides this (tests point it at a mock).
pub fn default_base(key: &str) -> &'static str {
    if key.starts_with("sk_live_") {
        "https://api.bachs.io"
    } else {
        "https://sandbox-api.bachs.io"
    }
}

/// "3000.00" -> 300000. Integer parsing only, never floats. Rejects more than 2 decimals
/// unless the extra digits are zeros.
pub fn decimal_to_minor(s: &str) -> Option<i64> {
    let s = s.trim();
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (keep, extra) = if frac.len() > 2 { frac.split_at(2) } else { (frac, "") };
    if extra.bytes().any(|b| b != b'0') {
        return None;
    }
    let cents: i64 = format!("{:0<2}", keep).parse().ok()?;
    whole.parse::<i64>().ok()?.checked_mul(100)?.checked_add(cents)
}

pub fn minor_to_decimal(minor: i64) -> String {
    format!("{}.{:02}", minor / 100, minor % 100)
}

impl Bachs {
    pub fn new(http: reqwest::Client, key: Option<SecretString>, base_override: Option<String>) -> Self {
        let base = base_override
            .map(|b| b.trim_end_matches('/').to_string())
            .unwrap_or_else(|| default_base(key.as_ref().map(|k| k.expose_secret()).unwrap_or("")).to_string());
        Self { http, key, base }
    }

    fn key(&self) -> AppResult<&str> {
        self.key
            .as_ref()
            .map(|k| k.expose_secret())
            .ok_or_else(|| AppError::Upstream("payments are not configured (BACHS_API_KEY)".into()))
    }

    async fn error_text(resp: reqwest::Response) -> String {
        let status = resp.status();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        format!(
            "{status}: {}",
            v.get("detail").and_then(|d| d.as_str()).unwrap_or("no detail")
        )
    }

    pub async fn create_checkout(
        &self,
        email: &str,
        amount_minor: i64,
        reference: &str,
        urls: Option<(&str, &str)>,
    ) -> AppResult<CheckoutCreated> {
        let mut body = json!({
            "pricing": { "currency": "NGN", "amount": minor_to_decimal(amount_minor) },
            "customer": { "email": email },
            "reference": reference,
            "metadata": { "reference": reference },
        });
        if let Some((ok, cancel)) = urls {
            body["success_url"] = json!(ok);
            body["cancel_url"] = json!(cancel);
        }
        let resp = self
            .http
            .post(format!("{}/v1/checkout-sessions", self.base))
            .bearer_auth(self.key()?)
            .header("Idempotency-Key", format!("checkout-{reference}"))
            .timeout(Duration::from_secs(15))
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(AppError::Upstream(format!(
                "bachs create checkout failed: {}",
                Self::error_text(resp).await
            )));
        }
        Ok(resp.json().await?)
    }

    pub async fn retrieve(&self, checkout_id: &str) -> AppResult<CheckoutSession> {
        let resp = self
            .http
            .get(format!(
                "{}/v1/checkout-sessions/{}",
                self.base,
                percent_encoding::utf8_percent_encode(checkout_id, percent_encoding::NON_ALPHANUMERIC)
            ))
            .bearer_auth(self.key()?)
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(AppError::Upstream(format!(
                "bachs retrieve failed: {}",
                Self::error_text(resp).await
            )));
        }
        Ok(resp.json().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals() {
        assert_eq!(decimal_to_minor("3000.00"), Some(300_000));
        assert_eq!(decimal_to_minor("3000"), Some(300_000));
        assert_eq!(decimal_to_minor("500.5"), Some(50_050));
        assert_eq!(decimal_to_minor("500.000"), Some(50_000));
        assert_eq!(decimal_to_minor("500.001"), None);
        assert_eq!(decimal_to_minor("-1.00"), None);
        assert_eq!(decimal_to_minor("abc"), None);
        assert_eq!(decimal_to_minor(""), None);
        assert_eq!(minor_to_decimal(300_000), "3000.00");
        assert_eq!(minor_to_decimal(50_050), "500.50");
    }

    #[test]
    fn base_follows_key() {
        assert_eq!(default_base("sk_live_x"), "https://api.bachs.io");
        assert_eq!(default_base("sk_sandbox_x"), "https://sandbox-api.bachs.io");
    }
}