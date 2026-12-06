-- SocraSeek schema v1 (clean break from the Django schema).
-- Money is stored as integer kobo. Timestamps are timestamptz (UTC).

CREATE EXTENSION IF NOT EXISTS pgcrypto;

CREATE TABLE users (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email                 TEXT        NOT NULL,
    username              TEXT        NOT NULL,
    first_name            TEXT        NOT NULL DEFAULT '',
    last_name             TEXT        NOT NULL DEFAULT '',
    -- NULL for accounts that only ever signed in with Google.
    password_hash         TEXT,
    email_verified        BOOLEAN     NOT NULL DEFAULT FALSE,
    is_active             BOOLEAN     NOT NULL DEFAULT TRUE,
    is_admin              BOOLEAN     NOT NULL DEFAULT FALSE,
    -- 'free' | 'student' | 'premium'. Expiry is evaluated at read time
    -- (plan_expires_at), never by mutating the row from a GET request.
    plan                  TEXT        NOT NULL DEFAULT 'free'
                          CHECK (plan IN ('free', 'student', 'premium')),
    plan_expires_at       TIMESTAMPTZ,
    free_generations_used INTEGER     NOT NULL DEFAULT 0 CHECK (free_generations_used >= 0),
    premium_credits       INTEGER     NOT NULL DEFAULT 0 CHECK (premium_credits >= 0),
    -- Bumped on password change/reset and "log out everywhere"; access tokens
    -- carry it and are rejected when it no longer matches.
    token_version         INTEGER     NOT NULL DEFAULT 0,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX users_email_lower_key    ON users (lower(email));
CREATE UNIQUE INDEX users_username_lower_key ON users (lower(username));

CREATE TABLE refresh_tokens (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id     UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash  TEXT        NOT NULL UNIQUE,   -- sha256 hex of the opaque token
    expires_at  TIMESTAMPTZ NOT NULL,
    revoked_at  TIMESTAMPTZ,
    user_agent  TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX refresh_tokens_user_idx ON refresh_tokens (user_id);

-- Single-use, hashed, expiring tokens for e-mail verification and password reset.
CREATE TABLE email_tokens (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id     UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind        TEXT        NOT NULL CHECK (kind IN ('verify_email', 'reset_password')),
    token_hash  TEXT        NOT NULL UNIQUE,
    expires_at  TIMESTAMPTZ NOT NULL,
    used_at     TIMESTAMPTZ,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX email_tokens_user_kind_idx ON email_tokens (user_id, kind);

CREATE TABLE device_fingerprints (
    id          BIGSERIAL PRIMARY KEY,
    user_id     UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    fingerprint TEXT        NOT NULL,
    ip          INET,
    user_agent  TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (user_id, fingerprint)
);
CREATE INDEX device_fingerprints_fp_idx ON device_fingerprints (fingerprint);

CREATE TABLE documents (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id               UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title                 TEXT        NOT NULL,
    original_filename     TEXT        NOT NULL,
    upload_key            TEXT,                 -- raw upload; deleted after success/terminal failure
    past_questions_key    TEXT,
    past_questions_kind   TEXT,                 -- 'pdf' | 'docx' | 'image'
    study_kind            TEXT        NOT NULL DEFAULT 'pdf',
    status                TEXT        NOT NULL DEFAULT 'queued'
                          CHECK (status IN ('queued', 'processing', 'completed', 'failed')),
    stage                 TEXT        NOT NULL DEFAULT 'queued',
    progress              SMALLINT    NOT NULL DEFAULT 0 CHECK (progress BETWEEN 0 AND 100),
    stage_message         TEXT,
    error_message         TEXT,
    is_premium_generation BOOLEAN     NOT NULL DEFAULT FALSE,
    -- What was charged for this job, so a terminal failure can refund exactly it.
    charge_source         TEXT        NOT NULL DEFAULT 'free'
                          CHECK (charge_source IN ('free', 'credit', 'subscription')),
    charge_refunded       BOOLEAN     NOT NULL DEFAULT FALSE,
    -- Community sharing is opt-in (was opt-out/implicit in the Django app).
    is_public             BOOLEAN     NOT NULL DEFAULT FALSE,
    summary               TEXT,
    qa                    JSONB,
    flashcards            JSONB,
    pdf_key               TEXT,
    audio_key             TEXT,
    attempts              INTEGER     NOT NULL DEFAULT 0,
    processing_ms         BIGINT,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at          TIMESTAMPTZ,
    deleted_at            TIMESTAMPTZ
);
CREATE INDEX documents_user_idx      ON documents (user_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX documents_community_idx ON documents (created_at DESC, id)
    WHERE is_public AND deleted_at IS NULL AND status = 'completed';
CREATE INDEX documents_reaper_idx    ON documents (updated_at) WHERE status IN ('queued', 'processing');

CREATE TABLE quizzes (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    document_id     UUID        NOT NULL UNIQUE REFERENCES documents(id) ON DELETE CASCADE,
    name            TEXT        NOT NULL,
    total_questions INTEGER     NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE questions (
    id            BIGSERIAL PRIMARY KEY,
    quiz_id       UUID     NOT NULL REFERENCES quizzes(id) ON DELETE CASCADE,
    position      INTEGER  NOT NULL,
    text          TEXT     NOT NULL,
    options       JSONB    NOT NULL,            -- JSON array of exactly 4 strings
    correct_index SMALLINT NOT NULL CHECK (correct_index BETWEEN 0 AND 3),
    explanation   TEXT,
    difficulty    TEXT     NOT NULL DEFAULT 'medium'
);
CREATE INDEX questions_quiz_idx ON questions (quiz_id, position);

CREATE TABLE quiz_attempts (
    id         BIGSERIAL PRIMARY KEY,
    user_id    UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    quiz_id    UUID        NOT NULL REFERENCES quizzes(id) ON DELETE CASCADE,
    score      INTEGER     NOT NULL,
    total      INTEGER     NOT NULL,
    passed     BOOLEAN     NOT NULL,
    answers    JSONB       NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX quiz_attempts_user_quiz_idx ON quiz_attempts (user_id, quiz_id, created_at DESC);

CREATE TABLE transactions (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id           UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    reference         TEXT        NOT NULL UNIQUE,
    product           TEXT        NOT NULL CHECK (product IN ('student', 'premium', 'credit')),
    amount_kobo       BIGINT      NOT NULL CHECK (amount_kobo > 0),
    currency          TEXT        NOT NULL DEFAULT 'NGN',
    status            TEXT        NOT NULL DEFAULT 'pending'
                      CHECK (status IN ('pending', 'succeeded', 'failed', 'rejected')),
    authorization_url TEXT,
    access_code       TEXT,
    failure_reason    TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at      TIMESTAMPTZ
);
CREATE INDEX transactions_user_idx ON transactions (user_id, created_at DESC);

-- Security-relevant events only (payments, auth). Routine request logging goes to
-- structured stdout logs, not the database.
CREATE TABLE audit_events (
    id         BIGSERIAL PRIMARY KEY,
    user_id    UUID REFERENCES users(id) ON DELETE SET NULL,
    kind       TEXT        NOT NULL,
    detail     JSONB       NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX audit_events_created_idx ON audit_events (created_at DESC);
