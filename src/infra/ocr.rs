//! OCR for image uploads (past-question photos) via OCR.space.

use anyhow::{anyhow, Result};
use reqwest::multipart::{Form, Part};
use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;
use std::time::Duration;

pub async fn ocr_image(
    http: &reqwest::Client,
    key: &SecretString,
    bytes: Vec<u8>,
    filename: &str,
) -> Result<String> {
    let part = Part::bytes(bytes).file_name(filename.to_string());
    let form = Form::new()
        .part("file", part)
        .text("OCREngine", "2")
        .text("language", "eng");
    let resp: Value = http
        .post("https://api.ocr.space/parse/image")
        .header("apikey", key.expose_secret())
        .timeout(Duration::from_secs(60))
        .multipart(form)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    if resp.get("IsErroredOnProcessing").and_then(Value::as_bool) == Some(true) {
        return Err(anyhow!("OCR provider reported an error"));
    }
    let text = resp
        .get("ParsedResults")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .filter_map(|r| r.get("ParsedText").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    Ok(text)
}
