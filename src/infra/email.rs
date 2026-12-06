//! Transactional e-mail through Brevo's HTTP API. Sending happens inside a background job
//! (see `workers::email_job`) so a slow provider never blocks a request, and failures retry.

use anyhow::{anyhow, Result};
use secrecy::{ExposeSecret, SecretString};
use serde_json::json;
use std::time::Duration;

#[derive(Clone)]
pub struct Mailer {
    http: reqwest::Client,
    api_key: Option<SecretString>,
    from: String,
    from_name: String,
}

impl Mailer {
    pub fn new(
        http: reqwest::Client,
        api_key: Option<SecretString>,
        from: String,
        from_name: String,
    ) -> Self {
        Self { http, api_key, from, from_name }
    }

    pub async fn send(&self, to: &str, subject: &str, text: &str, html: Option<&str>) -> Result<()> {
        let Some(key) = &self.api_key else {
            // Development without a provider: never silently succeed in release builds.
            if cfg!(debug_assertions) {
                tracing::warn!(%to, %subject, body = %text, "BREVO_API_KEY not set; e-mail logged instead of sent");
                return Ok(());
            }
            return Err(anyhow!("BREVO_API_KEY is not configured"));
        };
        let resp = self
            .http
            .post("https://api.brevo.com/v3/smtp/email")
            .header("api-key", key.expose_secret())
            .timeout(Duration::from_secs(15))
            .json(&{
                let mut body = json!({
                    "sender": { "name": self.from_name, "email": self.from },
                    "to": [{ "email": to }],
                    "subject": subject,
                    "textContent": text,
                });
                if let Some(h) = html {
                    body["htmlContent"] = json!(h);
                }
                body
            })
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("e-mail provider returned HTTP {}", resp.status()));
        }
        Ok(())
    }
}