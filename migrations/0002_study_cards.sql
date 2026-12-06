-- SocraSeek v2: the product is now Q&A study sets (cards) studied Socratically, not summaries,
-- PDFs, audio files or multiple-choice quizzes. Nothing was deployed on the v1 schema, so the
-- old artefacts are dropped rather than migrated.

DROP TABLE IF EXISTS quiz_attempts;
DROP TABLE IF EXISTS questions;
DROP TABLE IF EXISTS quizzes;

ALTER TABLE documents
    DROP COLUMN IF EXISTS summary,
    DROP COLUMN IF EXISTS qa,
    DROP COLUMN IF EXISTS flashcards,
    DROP COLUMN IF EXISTS pdf_key,
    DROP COLUMN IF EXISTS audio_key,
    ADD COLUMN card_count INTEGER NOT NULL DEFAULT 0 CHECK (card_count >= 0);

-- One row per question. `answer` is plain text; lines starting with "- " are list items.
CREATE TABLE cards (
    id              BIGSERIAL PRIMARY KEY,
    document_id     UUID     NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    position        INTEGER  NOT NULL,
    topic           TEXT     NOT NULL,
    question        TEXT     NOT NULL,
    answer          TEXT     NOT NULL,
    -- JSON array of 0-2 guiding questions that lead towards the answer without stating it.
    hints           JSONB    NOT NULL DEFAULT '[]'::jsonb,
    -- The "go deeper" follow-up (why / what if / contrast). Both empty when not supported.
    deeper_question TEXT     NOT NULL DEFAULT '',
    deeper_answer   TEXT     NOT NULL DEFAULT ''
);
CREATE INDEX cards_document_idx ON cards (document_id, position);

-- Leitner-style spaced repetition, per user per card (public sets are studied by many users).
CREATE TABLE card_progress (
    user_id      UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    card_id      BIGINT      NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    level        SMALLINT    NOT NULL DEFAULT 0 CHECK (level BETWEEN 0 AND 5),
    due_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    seen_count   INTEGER     NOT NULL DEFAULT 0,
    got_count    INTEGER     NOT NULL DEFAULT 0,
    missed_count INTEGER     NOT NULL DEFAULT 0,
    last_grade   TEXT        CHECK (last_grade IN ('got', 'partial', 'missed')),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, card_id)
);
CREATE INDEX card_progress_due_idx ON card_progress (user_id, due_at);

-- A "test": a self-graded run without hints. Grades are the student's own, by design.
CREATE TABLE test_attempts (
    id          BIGSERIAL PRIMARY KEY,
    user_id     UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    document_id UUID        NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    got         INTEGER     NOT NULL,
    partial     INTEGER     NOT NULL,
    missed      INTEGER     NOT NULL,
    total       INTEGER     NOT NULL,
    percentage  INTEGER     NOT NULL,
    by_topic    JSONB       NOT NULL DEFAULT '[]'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX test_attempts_user_doc_idx ON test_attempts (user_id, document_id, created_at DESC);
