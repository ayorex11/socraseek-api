//! S3-compatible object storage (Cloudflare R2). All objects are PRIVATE: clients only
//! ever receive short-lived presigned URLs, so entitlement checks cannot be bypassed by
//! guessing or sharing a public URL (the Django setup used public-read).

use anyhow::{Context, Result};
use aws_sdk_s3::{
    config::{Credentials, Region},
    presigning::PresigningConfig,
    primitives::ByteStream,
    Client,
};
use secrecy::ExposeSecret;
use std::time::Duration;

use crate::config::Config;

#[derive(Clone)]
pub struct Storage {
    client: Client,
    bucket: String,
}

impl Storage {
    pub fn new(cfg: &Config) -> Self {
        let creds = Credentials::new(
            cfg.s3_access_key.expose_secret(),
            cfg.s3_secret_key.expose_secret(),
            None,
            None,
            "socraseek-static",
        );
        let conf = aws_sdk_s3::config::Builder::new()
            .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
            .region(Region::new(cfg.s3_region.clone()))
            .endpoint_url(cfg.s3_endpoint.clone())
            .credentials_provider(creds)
            .force_path_style(true)
            // R2 rejects the SDK's default optional checksums on some operations.
            .request_checksum_calculation(
                aws_sdk_s3::config::RequestChecksumCalculation::WhenRequired,
            )
            .build();
        Self {
            client: Client::from_conf(conf),
            bucket: cfg.s3_bucket.clone(),
        }
    }

    pub async fn put(&self, key: &str, body: Vec<u8>, content_type: &str) -> Result<()> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_type(content_type)
            .body(ByteStream::from(body))
            .send()
            .await
            .with_context(|| format!("put_object {key}"))?;
        Ok(())
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        let out = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .with_context(|| format!("get_object {key}"))?;
        let bytes = out
            .body
            .collect()
            .await
            .with_context(|| format!("read body {key}"))?
            .into_bytes();
        Ok(bytes.to_vec())
    }

    /// Best effort: a failed cleanup must never fail a request or a job.
    pub async fn delete(&self, key: &str) {
        if let Err(e) = self
            .client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
        {
            tracing::warn!(key, error = %e, "failed to delete object");
        }
    }

    /// Presigned GET. `download_name = Some(..)` forces `attachment`; `None` serves inline
    /// so the in-browser viewers keep working.
    #[allow(dead_code)]
    pub async fn presign_get(
        &self,
        key: &str,
        ttl: Duration,
        download_name: Option<&str>,
    ) -> Result<String> {
        let mut req = self.client.get_object().bucket(&self.bucket).key(key);
        req = match download_name {
            Some(name) => req.response_content_disposition(format!(
                "attachment; filename=\"{}\"",
                sanitize_filename(name)
            )),
            None => req.response_content_disposition("inline"),
        };
        let presigned = req
            .presigned(PresigningConfig::expires_in(ttl).context("presign ttl")?)
            .await
            .context("presign get")?;
        Ok(presigned.uri().to_string())
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "download".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize_filename;

    #[test]
    fn filenames_cannot_break_headers() {
        assert_eq!(sanitize_filename("a b\"c\r\n.pdf"), "a_b_c__.pdf");
        assert_eq!(sanitize_filename(""), "download");
    }
}
