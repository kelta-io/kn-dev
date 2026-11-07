-- Spec p2/19 R7 (annex §4): the setup audit trail pages metadata history newest first by
-- (created_at, id), a live keyset. The index serves that order per tenant; the trigger keeps a
-- version's sort key and facts immutable, so a cursor never sees an entry move.
CREATE INDEX record_version_by_time ON record_version (tenant_id, created_at DESC, id DESC);

CREATE FUNCTION record_version_append_only() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'record_version is append-only' USING ERRCODE = 'restrict_violation';
END
$$;

CREATE TRIGGER record_version_append_only BEFORE UPDATE ON record_version
    FOR EACH ROW EXECUTE FUNCTION record_version_append_only();
