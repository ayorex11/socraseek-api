-- A short verbatim excerpt of the source text that supports each card's answer. The tutor reads it
-- so it can only state what the material says. Nullable: cards made before this have none.
ALTER TABLE cards ADD COLUMN IF NOT EXISTS source TEXT;
