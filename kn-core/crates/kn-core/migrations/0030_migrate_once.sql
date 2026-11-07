-- Kelta Next core schema 0030 (spec p2/18): the one-time post-migrate steps. A step that must run
-- at most once records its name here in its own transaction, and every later `migrate` skips it.

CREATE TABLE migrate_once_step (
    id uuid PRIMARY KEY,
    name text NOT NULL UNIQUE CHECK (char_length(name) <= 100),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

DO $$
BEGIN
    EXECUTE 'ALTER TABLE migrate_once_step ENABLE ROW LEVEL SECURITY';
    EXECUTE 'ALTER TABLE ONLY migrate_once_step FORCE ROW LEVEL SECURITY';
END
$$;
