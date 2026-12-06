use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Document {
    pub id: Uuid,
    pub user_id: Uuid,
    pub title: String,
    pub original_filename: String,
    pub status: String,
    pub stage: String,
    pub progress: i16,
    pub stage_message: Option<String>,
    pub error_message: Option<String>,
    pub is_premium_generation: bool,
    pub is_public: bool,
    pub card_count: i32,
    pub processing_ms: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

pub const DOC_COLS: &str = "d.id, d.user_id, d.title, d.original_filename, d.status, d.stage, \
    d.progress, d.stage_message, d.error_message, d.is_premium_generation, d.is_public, \
    d.card_count, d.processing_ms, d.created_at, d.completed_at";

/// A study set as shown in lists and progress updates.
#[derive(Debug, Serialize)]
pub struct DocumentSummary {
    pub id: Uuid,
    pub title: String,
    pub status: String,
    pub stage: String,
    pub progress: i16,
    pub stage_message: Option<String>,
    pub error_message: Option<String>,
    pub is_premium_generation: bool,
    pub is_public: bool,
    pub card_count: i32,
    pub processing_ms: Option<i64>,
    pub created_at: DateTime<Utc>,
}

impl From<&Document> for DocumentSummary {
    fn from(d: &Document) -> Self {
        Self {
            id: d.id,
            title: d.title.clone(),
            status: d.status.clone(),
            stage: d.stage.clone(),
            progress: d.progress,
            stage_message: d.stage_message.clone(),
            error_message: d.error_message.clone(),
            is_premium_generation: d.is_premium_generation,
            is_public: d.is_public,
            card_count: d.card_count,
            processing_ms: d.processing_ms,
            created_at: d.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TopicCount {
    pub topic: String,
    pub cards: i64,
}

#[derive(Debug, Serialize)]
pub struct DocumentDetail {
    #[serde(flatten)]
    pub meta: DocumentSummary,
    pub topics: Vec<TopicCount>,
    pub is_owner: bool,
}

#[derive(Debug, Deserialize)]
pub struct VisibilityReq {
    pub is_public: bool,
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub limit: Option<i64>,
    /// RFC3339 `created_at` of the last item of the previous page.
    pub before: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_before: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Pdf,
    Docx,
    Png,
    Jpeg,
}

impl FileKind {
    pub fn ext(self) -> &'static str {
        match self {
            FileKind::Pdf => "pdf",
            FileKind::Docx => "docx",
            FileKind::Png => "png",
            FileKind::Jpeg => "jpg",
        }
    }
    pub fn as_db(self) -> &'static str {
        match self {
            FileKind::Pdf => "pdf",
            FileKind::Docx => "docx",
            FileKind::Png | FileKind::Jpeg => "image",
        }
    }
    pub fn content_type(self) -> &'static str {
        match self {
            FileKind::Pdf => "application/pdf",
            FileKind::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            FileKind::Png => "image/png",
            FileKind::Jpeg => "image/jpeg",
        }
    }
}

/// Decide the file type from its *content*, never from the client-supplied name or MIME type.
pub fn sniff_kind(head: &[u8]) -> Option<FileKind> {
    if head.len() >= 5 && head[..head.len().min(1024)].windows(5).any(|w| w == b"%PDF-") && head.starts_with(b"%PDF-") {
        return Some(FileKind::Pdf);
    }
    if head.starts_with(b"PK\x03\x04") {
        return Some(FileKind::Docx);
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(FileKind::Png);
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(FileKind::Jpeg);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing() {
        assert_eq!(sniff_kind(b"%PDF-1.7\n..."), Some(FileKind::Pdf));
        assert_eq!(sniff_kind(b"PK\x03\x04rest"), Some(FileKind::Docx));
        assert_eq!(sniff_kind(b"\x89PNG\r\n\x1a\nxx"), Some(FileKind::Png));
        assert_eq!(sniff_kind(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(FileKind::Jpeg));
        assert_eq!(sniff_kind(b"MZ\x90\x00 exe"), None);
        assert_eq!(sniff_kind(b"<html>"), None);
        assert_eq!(sniff_kind(b""), None);
    }
}
