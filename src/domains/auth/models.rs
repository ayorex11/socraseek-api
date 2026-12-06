use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

pub const FREE_GENERATION_LIMIT: i32 = 3;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub username: String,
    pub first_name: String,
    pub last_name: String,
    pub password_hash: Option<String>,
    pub email_verified: bool,
    pub is_active: bool,
    pub is_admin: bool,
    pub plan: String,
    pub plan_expires_at: Option<DateTime<Utc>>,
    pub free_generations_used: i32,
    pub premium_credits: i32,
    pub token_version: i32,
    pub created_at: DateTime<Utc>,
}

impl User {
    /// True for an unexpired student/premium subscription. Expiry is computed on read, so no
    /// background job or request-time mutation is needed to "downgrade" anyone.
    pub fn has_active_subscription(&self) -> bool {
        self.plan != "free"
            && self
                .plan_expires_at
                .map(|t| t > Utc::now())
                .unwrap_or(false)
    }

    pub fn effective_plan(&self) -> &str {
        if self.has_active_subscription() {
            &self.plan
        } else {
            "free"
        }
    }
}

/// What the client is allowed to see about a user.
#[derive(Debug, Serialize)]
pub struct UserDto {
    pub id: Uuid,
    pub email: String,
    pub username: String,
    pub first_name: String,
    pub last_name: String,
    pub email_verified: bool,
    pub plan: String,
    pub plan_expires_at: Option<DateTime<Utc>>,
    pub free_generations_used: i32,
    pub free_generations_limit: i32,
    pub premium_credits: i32,
    pub is_admin: bool,
}

impl From<&User> for UserDto {
    fn from(u: &User) -> Self {
        Self {
            id: u.id,
            email: u.email.clone(),
            username: u.username.clone(),
            first_name: u.first_name.clone(),
            last_name: u.last_name.clone(),
            email_verified: u.email_verified,
            plan: u.effective_plan().to_string(),
            plan_expires_at: if u.has_active_subscription() { u.plan_expires_at } else { None },
            free_generations_used: u.free_generations_used,
            free_generations_limit: FREE_GENERATION_LIMIT,
            premium_credits: u.premium_credits,
            is_admin: u.is_admin,
        }
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct RegisterReq {
    #[validate(email, length(max = 254))]
    pub email: String,
    #[validate(length(min = 3, max = 32), custom(function = "validate_username"))]
    pub username: String,
    #[validate(length(max = 100))]
    #[serde(default)]
    pub first_name: String,
    #[validate(length(max = 100))]
    #[serde(default)]
    pub last_name: String,
    #[validate(length(min = 8, max = 128))]
    pub password: String,
}

fn validate_username(u: &str) -> Result<(), validator::ValidationError> {
    if u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-') {
        Ok(())
    } else {
        Err(validator::ValidationError::new("username_chars"))
    }
}

#[derive(Debug, Deserialize, Validate)]
pub struct LoginReq {
    /// Accepts either an e-mail address or a username (old clients sent `email` or `username`).
    #[serde(alias = "email", alias = "username")]
    #[validate(length(min = 1, max = 254))]
    pub identifier: String,
    #[validate(length(min = 1, max = 128))]
    pub password: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct TokenReq {
    #[validate(length(min = 20, max = 200))]
    pub token: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct EmailReq {
    #[validate(email, length(max = 254))]
    pub email: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct ResetPasswordReq {
    #[validate(length(min = 20, max = 200))]
    pub token: String,
    #[validate(length(min = 8, max = 128))]
    pub new_password: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct ChangePasswordReq {
    #[validate(length(min = 1, max = 128))]
    pub current_password: String,
    #[validate(length(min = 8, max = 128))]
    pub new_password: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct GoogleReq {
    #[validate(length(min = 20, max = 4096))]
    pub credential: String,
}

#[derive(Debug, Serialize)]
pub struct SessionResp {
    pub user: UserDto,
    pub is_new_user: bool,
}

#[derive(Debug, Serialize)]
pub struct MessageResp {
    pub message: &'static str,
}
