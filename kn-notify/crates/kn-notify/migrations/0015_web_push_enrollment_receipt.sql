-- P6.14 A7: replay receipt for one signed browser enrollment. No provider endpoint, body,
-- plaintext subscription, bearer token or private key is stored. Device deletion cannot remove
-- a consumed nonce during its validity window. Core deletes it once no assertion can name its nonce.
CREATE TABLE notify.web_push_enrollment_receipt (
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 16),
    assertion_commitment bytea NOT NULL CHECK (octet_length(assertion_commitment) = 32),
    purpose text NOT NULL DEFAULT 'web-push-enrollment' CHECK (purpose = 'web-push-enrollment'),
    expires_at timestamptz NOT NULL CHECK (isfinite(expires_at)),
    retain_until timestamptz NOT NULL CHECK (isfinite(retain_until) AND retain_until >= expires_at + interval '5 minutes'),
    device_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id,nonce)
);
CREATE INDEX web_push_enrollment_receipt_expiry ON notify.web_push_enrollment_receipt(tenant_id,retain_until,nonce);
ALTER TABLE notify.web_push_enrollment_receipt ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY notify.web_push_enrollment_receipt FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON notify.web_push_enrollment_receipt FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- The commitment and expiry are immutable; completing a reserved receipt may attach its device
-- once in the same transaction. Deleting a device has no FK cascade to this replay boundary.
CREATE FUNCTION notify.web_push_enrollment_receipt_immutable() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog, public, notify
AS $$
BEGIN
    IF NEW.tenant_id IS DISTINCT FROM OLD.tenant_id OR NEW.nonce IS DISTINCT FROM OLD.nonce
       OR NEW.assertion_commitment IS DISTINCT FROM OLD.assertion_commitment
       OR NEW.purpose IS DISTINCT FROM OLD.purpose OR NEW.expires_at IS DISTINCT FROM OLD.expires_at
       OR NEW.retain_until IS DISTINCT FROM OLD.retain_until
       OR NEW.created_at IS DISTINCT FROM OLD.created_at OR OLD.device_id IS NOT NULL
       OR NEW.device_id IS NULL THEN
        RAISE EXCEPTION 'browser enrollment receipt is immutable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER web_push_enrollment_receipt_immutable BEFORE UPDATE ON notify.web_push_enrollment_receipt
    FOR EACH ROW EXECUTE FUNCTION notify.web_push_enrollment_receipt_immutable();
