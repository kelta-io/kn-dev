-- Kelta Next core schema 0250 (kn-dev spec p10/02 R16-R19): `idempotency_key` holds the key of a
-- `POST /api/operations` request, its request digest and, once the request commits, its answer.
-- The row is inserted first in the request's transaction and completed before the commit, so a
-- committed request leaves exactly one complete row and a rolled-back one leaves none. The
-- unique key decides a race between two requests with one key: the second blocks on the insert
-- until the first commits or rolls back. `principal` is the calling principal (the user, and the
-- install a delegated request acts through), so another principal's key is another key.
CREATE TABLE idempotency_key (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    principal text NOT NULL CHECK (char_length(principal) BETWEEN 1 AND 200),
    key text NOT NULL CHECK (char_length(key) BETWEEN 1 AND 128),
    request_digest text NOT NULL CHECK (request_digest ~ '^[0-9a-f]{64}$'),
    request_id text NOT NULL,
    status integer,
    response jsonb,
    compact boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, principal, key)
);
CREATE INDEX idempotency_key_created ON idempotency_key (tenant_id, created_at, id);
ALTER TABLE idempotency_key ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY idempotency_key FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON idempotency_key FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
