//! Gemini REST client with timeouts, exponential back-off + jitter, and a circuit breaker.
//!
//! Structured output: we ask for `application/json` and parse into typed structs instead of
//! regex-scraping prose (the Django parser). One call produces *all* the
//! cards, hints and follow-ups for a chunk of material.

use rand::Rng;
use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

use super::breaker::CircuitBreaker;

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    /// Worth retrying (timeouts, 429, 5xx).
    #[error("transient LLM error: {0}")]
    Transient(String),
    /// Retrying will not help (bad request, blocked content, unparsable output).
    #[error("LLM error: {0}")]
    Permanent(String),
    #[error("LLM circuit breaker open")]
    CircuitOpen,
}

#[derive(Clone)]
pub struct Gemini {
    http: reqwest::Client,
    key: SecretString,
    model: String,
    /// Tried when the main model keeps failing with overload/quota errors.
    fallback: Option<String>,
    base: String,
    breaker: Arc<CircuitBreaker>,
}

const MAX_ATTEMPTS: u32 = 4;

impl Gemini {
    pub fn new(http: reqwest::Client, key: SecretString, model: String, fallback: Option<String>, base: String) -> Self {
        Self {
            http,
            key,
            model,
            fallback,
            base,
            breaker: Arc::new(CircuitBreaker::new(5, 30)),
        }
    }

    /// JSON generation parsed into `T`. With a `schema`, Gemini constrains its output to it,
    /// which all but removes malformed JSON. Output that still fails to parse (or was cut off at
    /// the token limit) is retried: it is sampling noise, and a second draw usually parses.
    pub async fn generate_json<T: DeserializeOwned>(
        &self,
        system: &str,
        prompt: &str,
        max_tokens: u32,
        schema: Option<Value>,
    ) -> Result<T, LlmError> {
        let mut body = self.text_body(system, prompt, max_tokens, true);
        if let Some(s) = schema {
            body["generationConfig"]["responseSchema"] = s;
        }
        let mut last = String::new();
        for attempt in 0..3u32 {
            let v = match self.call(&self.model, &body, true).await {
                Ok(v) => v,
                Err(e @ (LlmError::Transient(_) | LlmError::CircuitOpen)) => match &self.fallback {
                    Some(fb) if fb != &self.model => {
                        tracing::warn!(error = %e, fallback = %fb, "main model unavailable; using fallback model");
                        self.call(fb, &body, false).await?
                    }
                    _ => return Err(e),
                },
                Err(e) => return Err(e),
            };
            let finish = v
                .pointer("/candidates/0/finishReason")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if finish == "MAX_TOKENS" {
                // The reply hit the output limit, so it is cut off even if it happens to parse.
                tracing::warn!(attempt, "model output truncated (MAX_TOKENS); retrying");
                last = "model output was truncated (MAX_TOKENS)".to_string();
                continue;
            }
            let text = extract_text(&v)?;
            let cleaned = strip_code_fence(&text);
            match serde_json::from_str::<T>(cleaned) {
                Ok(t) => return Ok(t),
                Err(e) => {
                    // Server log only (never sent to the client): where the JSON broke.
                    let at = e.column().min(cleaned.len());
                    let around: String = cleaned
                        .lines()
                        .nth(e.line().saturating_sub(1))
                        .unwrap_or("")
                        .chars()
                        .take(160)
                        .collect();
                    tracing::warn!(attempt, finish_reason = %finish, error = %e, col = at, line_text = %around, "model returned unparsable JSON");
                    last = format!("model returned invalid JSON ({finish}): {e}");
                }
            }
        }
        Err(LlmError::Permanent(last))
    }

    fn text_body(&self, system: &str, prompt: &str, max_tokens: u32, json_mode: bool) -> Value {
        let mut gen = json!({
            "temperature": 0.4,
            "maxOutputTokens": max_tokens,
            // We do not need hidden reasoning for extraction/summarisation; this cuts
            // latency and cost, and keeps maxOutputTokens for the visible answer.
            "thinkingConfig": { "thinkingBudget": 0 }
        });
        if json_mode {
            gen["responseMimeType"] = json!("application/json");
        }
        json!({
            "systemInstruction": { "parts": [{ "text": system }] },
            "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
            "generationConfig": gen
        })
    }

    async fn call(&self, model: &str, body: &Value, use_breaker: bool) -> Result<Value, LlmError> {
        if use_breaker && !self.breaker.allow() {
            return Err(LlmError::CircuitOpen);
        }
        let url = format!("{}/{model}:generateContent", self.base);
        let mut last: Option<LlmError> = None;

        for attempt in 0..MAX_ATTEMPTS {
            if attempt > 0 {
                let base = 1u64 << attempt; // 2s, 4s, 8s
                let jitter = rand::thread_rng().gen_range(0..500);
                tokio::time::sleep(Duration::from_millis(base * 1000 + jitter)).await;
            }
            let resp = self
                .http
                .post(&url)
                .header("x-goog-api-key", self.key.expose_secret())
                .timeout(Duration::from_secs(120))
                .json(body)
                .send()
                .await;

            match resp {
                Ok(r) if r.status().is_success() => {
                    if use_breaker {
                        self.breaker.record_success();
                    }
                    return r
                        .json::<Value>()
                        .await
                        .map_err(|e| LlmError::Transient(format!("bad response body: {e}")));
                }
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await.unwrap_or_default();
                    let snippet: String = text.chars().take(300).collect();
                    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                        last = Some(LlmError::Transient(format!("HTTP {status}: {snippet}")));
                        continue;
                    }
                    // 4xx other than 429: our request is wrong; retrying cannot help and a
                    // permanent failure must not trip the breaker for other users.
                    return Err(LlmError::Permanent(format!("HTTP {status}: {snippet}")));
                }
                Err(e) => {
                    last = Some(LlmError::Transient(e.without_url().to_string()));
                }
            }
        }
        if use_breaker {
            self.breaker.record_failure();
        }
        Err(last.unwrap_or_else(|| LlmError::Transient("unknown".into())))
    }
}

fn extract_text(v: &Value) -> Result<String, LlmError> {
    if let Some(reason) = v.pointer("/promptFeedback/blockReason").and_then(Value::as_str) {
        return Err(LlmError::Permanent(format!("prompt blocked: {reason}")));
    }
    let parts = v
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
        .ok_or_else(|| LlmError::Permanent("response had no candidates".into()))?;
    let text: String = parts
        .iter()
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .collect();
    if text.trim().is_empty() {
        return Err(LlmError::Permanent("empty model output".into()));
    }
    Ok(text)
}

fn strip_code_fence(s: &str) -> &str {
    let t = s.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .unwrap_or(t);
    t.strip_suffix("```").unwrap_or(t).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_are_stripped() {
        assert_eq!(strip_code_fence("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_code_fence("{\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn extracts_text_and_blocks() {
        let ok = json!({"candidates":[{"content":{"parts":[{"text":"hi "},{"text":"there"}]}}]});
        assert_eq!(extract_text(&ok).unwrap(), "hi there");
        let blocked = json!({"promptFeedback":{"blockReason":"SAFETY"}});
        assert!(matches!(extract_text(&blocked), Err(LlmError::Permanent(_))));
    }
}
