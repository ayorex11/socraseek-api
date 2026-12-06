use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const SUBSCRIPTION_DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Product {
    Student,
    Premium,
    Credit,
}

impl Product {
    /// Prices live on the server only; the client never supplies an amount.
    /// Same prices as the Django app: ₦3,000 student, ₦7,500 premium, ₦500 per credit.
    pub fn amount_minor(self) -> i64 {
        match self {
            Product::Student => 3_000_00,
            Product::Premium => 7_500_00,
            Product::Credit => 500_00,
        }
    }

    pub fn as_db(self) -> &'static str {
        match self {
            Product::Student => "student",
            Product::Premium => "premium",
            Product::Credit => "credit",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "student" => Some(Product::Student),
            "premium" => Some(Product::Premium),
            "credit" => Some(Product::Credit),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct InitReq {
    pub product: Product,
}

#[derive(Debug, Serialize)]
pub struct InitResp {
    pub authorization_url: String,
    pub access_code: String,
    pub reference: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Transaction {
    pub id: Uuid,
    pub user_id: Uuid,
    pub reference: String,
    pub product: String,
    pub amount_kobo: i64,
    pub currency: String,
    pub status: String,
    pub authorization_url: Option<String>,
    pub access_code: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TransactionDto {
    pub reference: String,
    pub product: String,
    pub amount_kobo: i64,
    pub currency: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

/// What a payment provider (webhook payload or verify call) says happened.
#[derive(Debug, Clone)]
pub struct PaymentEvidence {
    pub reference: String,
    pub status: String,
    pub amount_kobo: i64,
    pub currency: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Fulfilled,
    AlreadyProcessed,
    Rejected,
    NotSuccessful,
}

/// Student pricing is only for real academic addresses.
///
/// Matches on the *structure* of the domain, not substrings: the Django version tested whether
/// "ac" or "edu" appeared anywhere in the domain, so `stack-mail.com` or `reduce.io` qualified.
/// Accepted: `*.edu`, and `*.edu.<cc>` / `*.ac.<cc>` with a two-letter country code
/// (`caleb.edu.ng`, `students.unilag.edu.ng`, `ox.ac.uk`).
pub fn is_student_email(email: &str) -> bool {
    let Some((_, domain)) = email.trim().to_ascii_lowercase().rsplit_once('@').map(|(l, d)| (l.to_string(), d.to_string())) else {
        return false;
    };
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|l| l.is_empty()) {
        return false;
    }
    let tld = labels[labels.len() - 1];
    if tld == "edu" && labels.len() >= 2 {
        return true;
    }
    if labels.len() >= 3 && tld.len() == 2 {
        let sld = labels[labels.len() - 2];
        return sld == "edu" || sld == "ac";
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn student_emails() {
        assert!(is_student_email("ayo@caleb.edu.ng"));
        assert!(is_student_email("x@students.unilag.edu.ng"));
        assert!(is_student_email("a@ox.ac.uk"));
        assert!(is_student_email("a@mit.edu"));
        assert!(is_student_email("A@MIT.EDU"));
    }

    #[test]
    fn not_student_emails() {
        // The substring bugs from the old implementation:
        assert!(!is_student_email("a@stack-mail.com"));
        assert!(!is_student_email("a@reduce.io"));
        assert!(!is_student_email("a@education.com"));
        assert!(!is_student_email("a@mac.com"));
        assert!(!is_student_email("a@gmail.com"));
        assert!(!is_student_email("a@edu.com"));
        assert!(!is_student_email("a@school.com"));
        assert!(!is_student_email("a@evil.edu.attacker.com"));
        assert!(!is_student_email("no-at-sign"));
        assert!(!is_student_email("a@.edu"));
    }

    #[test]
    fn prices_are_server_side() {
        assert_eq!(Product::Student.amount_minor(), 300_000);
        assert_eq!(Product::Premium.amount_minor(), 750_000);
        assert_eq!(Product::Credit.amount_minor(), 50_000);
    }
}
