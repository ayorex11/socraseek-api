-- AI-graded tests (paid feature). One row per grading call. It doubles as:
--   * the cache: the same user submitting the same answers for the same set gets the stored
--     result back instead of another Gemini call (double-submits, retries after a timeout);
--   * the daily cap counter: rows in the last 24 hours. Failed calls store nothing, so a
--     Gemini outage never uses up a student's allowance.
CREATE TABLE ai_gradings (
    id          BIGSERIAL   PRIMARY KEY,
    user_id     UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    document_id UUID        NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    input_hash  TEXT        NOT NULL,
    response    JSONB       NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (user_id, input_hash)
);
CREATE INDEX ai_gradings_user_time_idx ON ai_gradings (user_id, created_at DESC);