use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

// ---------------------------------------------------------------- spaced repetition

pub const MAX_LEVEL: i16 = 5;
/// A card at this level or above counts as "mastered" (it has been recalled at least 4 times
/// in a row across growing gaps).
pub const MASTERED_LEVEL: i16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    Got,
    Partial,
    Missed,
}

impl Grade {
    pub fn as_db(self) -> &'static str {
        match self {
            Grade::Got => "got",
            Grade::Partial => "partial",
            Grade::Missed => "missed",
        }
    }
}

/// Leitner boxes: recalling a card moves it up and pushes its next review further out; missing
/// it sends it back to the start and it is due immediately. "Partly" keeps the level and brings
/// the card back soon, so half-knowledge is revisited rather than rewarded or punished.
pub fn next_state(level: i16, grade: Grade) -> (i16, Duration) {
    match grade {
        Grade::Got => {
            let next = (level + 1).min(MAX_LEVEL);
            let days = match next {
                1 => 1,
                2 => 3,
                3 => 7,
                4 => 14,
                _ => 30,
            };
            (next, Duration::days(days))
        }
        Grade::Partial => {
            let wait = if level == 0 { Duration::minutes(10) } else { Duration::days(1) };
            (level, wait)
        }
        Grade::Missed => (0, Duration::zero()),
    }
}

/// Percentage for a self-graded test: "got" = 1 point, "partly" = half a point.
pub fn percentage(got: i32, partial: i32, total: i32) -> i32 {
    if total <= 0 {
        return 0;
    }
    (got * 100 + partial * 50) / total
}

// ---------------------------------------------------------------- cards

#[derive(Debug, sqlx::FromRow)]
pub struct CardRow {
    pub id: i64,
    pub position: i32,
    pub topic: String,
    pub question: String,
    pub answer: String,
    pub hints: Value,
    pub deeper_question: String,
    pub deeper_answer: String,
    pub level: Option<i16>,
    pub due_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct CardDto {
    pub id: i64,
    pub position: i32,
    pub topic: String,
    pub question: String,
    pub answer: String,
    pub hints: Vec<String>,
    pub deeper_question: String,
    pub deeper_answer: String,
    /// 0 = new or missed, up to 5.
    pub level: i16,
    pub is_new: bool,
    pub is_due: bool,
    pub mastered: bool,
}

impl CardDto {
    pub fn from_row(r: CardRow, now: DateTime<Utc>) -> Self {
        let level = r.level.unwrap_or(0);
        Self {
            id: r.id,
            position: r.position,
            topic: r.topic,
            question: r.question,
            answer: r.answer,
            hints: serde_json::from_value(r.hints).unwrap_or_default(),
            deeper_question: r.deeper_question,
            deeper_answer: r.deeper_answer,
            level,
            is_new: r.level.is_none(),
            is_due: r.due_at.map(|d| d <= now).unwrap_or(false),
            mastered: level >= MASTERED_LEVEL,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CardsResp {
    pub document_id: Uuid,
    pub title: String,
    pub cards: Vec<CardDto>,
}

// ---------------------------------------------------------------- reviews & tests

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Study,
    Voice,
    Test,
}

#[derive(Debug, Deserialize)]
pub struct GradeItem {
    pub card_id: i64,
    pub grade: Grade,
}

#[derive(Debug, Deserialize)]
pub struct ReviewReq {
    pub mode: Mode,
    pub grades: Vec<GradeItem>,
}

#[derive(Debug, Serialize, Deserialize, Default, Clone)]
pub struct TopicScore {
    pub topic: String,
    pub got: i32,
    pub partial: i32,
    pub missed: i32,
    pub total: i32,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TestResult {
    pub attempt_id: i64,
    pub got: i32,
    pub partial: i32,
    pub missed: i32,
    pub total: i32,
    pub percentage: i32,
    pub by_topic: Vec<TopicScore>,
}

#[derive(Debug, Serialize)]
pub struct ReviewResp {
    pub updated: usize,
    pub test: Option<TestResult>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AttemptDto {
    pub id: i64,
    pub got: i32,
    pub partial: i32,
    pub missed: i32,
    pub total: i32,
    pub percentage: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SummaryRow {
    pub document_id: Uuid,
    pub title: String,
    pub total: i32,
    pub started: i64,
    pub due: i64,
    pub mastered: i64,
}

#[derive(Debug, Serialize)]
pub struct SummaryItem {
    pub document_id: Uuid,
    pub title: String,
    pub total: i32,
    pub new: i64,
    pub due: i64,
    pub mastered: i64,
}

impl From<SummaryRow> for SummaryItem {
    fn from(r: SummaryRow) -> Self {
        Self {
            new: (r.total as i64 - r.started).max(0),
            document_id: r.document_id,
            title: r.title,
            total: r.total,
            due: r.due,
            mastered: r.mastered,
        }
    }
}

// ---------------------------------------------------------------- Socratic probe

pub const MAX_PROBE_TURNS: usize = 3;

#[derive(Debug, Deserialize)]
pub struct Turn {
    /// "student" or "tutor"
    pub role: String,
    pub text: String,
}

#[derive(Debug, Deserialize)]
pub struct ProbeReq {
    /// The student's latest attempt.
    pub answer: String,
    #[serde(default)]
    pub history: Vec<Turn>,
}

#[derive(Debug, Serialize)]
pub struct ProbeResp {
    /// "correct" | "partial" | "off_track"
    pub verdict: String,
    /// One short guiding question or confirmation. Never the reference answer.
    pub reply: String,
    pub ready_to_reveal: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn got_climbs_and_spaces_out() {
        let (l1, d1) = next_state(0, Grade::Got);
        assert_eq!((l1, d1), (1, Duration::days(1)));
        let (l2, d2) = next_state(l1, Grade::Got);
        assert_eq!((l2, d2), (2, Duration::days(3)));
        assert_eq!(next_state(5, Grade::Got), (5, Duration::days(30)));
    }

    #[test]
    fn missed_resets_and_is_due_now() {
        assert_eq!(next_state(4, Grade::Missed), (0, Duration::zero()));
    }

    #[test]
    fn partial_keeps_level_and_returns_soon() {
        assert_eq!(next_state(0, Grade::Partial), (0, Duration::minutes(10)));
        assert_eq!(next_state(3, Grade::Partial), (3, Duration::days(1)));
    }

    #[test]
    fn test_percentage() {
        assert_eq!(percentage(5, 0, 10), 50);
        assert_eq!(percentage(4, 2, 10), 50);
        assert_eq!(percentage(10, 0, 10), 100);
        assert_eq!(percentage(0, 0, 0), 0);
    }
}

// ---------------------------------------------------------------- AI grading (paid)

#[derive(Debug, Deserialize)]
pub struct AnswerItem {
    pub card_id: i64,
    #[serde(default)]
    pub answer: String,
}

#[derive(Debug, Deserialize)]
pub struct AiGradeReq {
    pub answers: Vec<AnswerItem>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AiItem {
    pub card_id: i64,
    pub verdict: Grade,
    /// One or two sentences on what was right or wrong.
    pub feedback: String,
    /// What to add or polish; empty when the answer was complete.
    pub improve: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AiGradeResp {
    pub test: TestResult,
    pub items: Vec<AiItem>,
    pub summary: String,
    /// True when this is the stored result of an identical earlier submission.
    #[serde(default)]
    pub cached: bool,
    /// Gradings left in the current 24 hours.
    #[serde(default)]
    pub remaining_today: i64,
}

#[derive(Debug, serde::Serialize)]
pub struct AiQuotaResp {
    pub limit: i64,
    pub remaining: i64,
}
