-- P6/15 B4: one private, tenant-bound receipt for a native Files intent. Terminal receipts and
-- public IDs are retained so replay, reapproval and compensation cannot target a different row.
CREATE TABLE public_media_receipt (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    upload_id uuid NOT NULL,
    attachment_id uuid NOT NULL,
    public_id uuid NOT NULL,
    collection_id uuid NOT NULL,
    media_record_id uuid NOT NULL,
    catalog_collection_id uuid NOT NULL,
    catalog_reference_field_id uuid NOT NULL,
    catalog_record_id uuid NOT NULL,
    source_jti uuid NOT NULL,
    source_body_sha256 text NOT NULL CHECK (char_length(source_body_sha256) = 43),
    origin text NOT NULL CHECK (origin IN ('GUEST', 'MEMBER')),
    state text NOT NULL CHECK (state IN ('RESERVED', 'AWAITING_APPROVAL', 'AUTHORIZED', 'COMMITTED', 'CANCELLED', 'REJECTED', 'REVOKED', 'COMPENSATED')),
    owner_user_id uuid,
    policy_generation bigint NOT NULL CHECK (policy_generation BETWEEN 1 AND 9007199254740991),
    publication_generation bigint NOT NULL CHECK (publication_generation BETWEEN 1 AND policy_generation),
    intake_generation bigint NOT NULL CHECK (intake_generation BETWEEN 1 AND policy_generation),
    authorization_generation bigint NOT NULL CHECK (authorization_generation BETWEEN 0 AND 9007199254740991),
    upload_expires_at timestamptz NOT NULL,
    reservation_expires_at timestamptz NOT NULL,
    original_size bigint CHECK (original_size BETWEEN 1 AND 26214400),
    original_sha256 text CHECK (original_sha256 ~ '^[0-9a-f]{64}$'),
    original_content_type text CHECK (original_content_type IN ('image/png', 'image/jpeg', 'image/gif', 'image/webp')),
    verified_etag text CHECK (char_length(verified_etag) BETWEEN 1 AND 256),
    committed_row_digest bytea CHECK (octet_length(committed_row_digest) = 32),
    committed_row_revision bigint CHECK (committed_row_revision >= 1),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, upload_id),
    UNIQUE (tenant_id, public_id),
    UNIQUE (tenant_id, source_jti),
    CHECK ((origin = 'GUEST' AND owner_user_id IS NULL AND original_size IS NOT NULL AND original_sha256 IS NOT NULL AND original_content_type IS NOT NULL)
        OR (origin = 'MEMBER' AND owner_user_id IS NOT NULL AND original_size IS NULL AND original_sha256 IS NULL AND original_content_type IS NULL)),
    CHECK (upload_id <> attachment_id AND upload_id <> public_id AND attachment_id <> public_id),
    CHECK (upload_expires_at <= reservation_expires_at)
);
CREATE UNIQUE INDEX public_media_receipt_live_attachment ON public_media_receipt (tenant_id, attachment_id)
    WHERE state IN ('RESERVED', 'AWAITING_APPROVAL', 'AUTHORIZED', 'COMMITTED');
CREATE UNIQUE INDEX public_media_receipt_live_media ON public_media_receipt (tenant_id, collection_id, media_record_id)
    WHERE state IN ('RESERVED', 'AWAITING_APPROVAL', 'AUTHORIZED', 'COMMITTED');
CREATE INDEX public_media_receipt_pending ON public_media_receipt (tenant_id, collection_id, reservation_expires_at)
    WHERE state IN ('RESERVED', 'AWAITING_APPROVAL');
ALTER TABLE public_media_receipt ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY public_media_receipt FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public_media_receipt FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_root_write_insert ON public_media_receipt AS RESTRICTIVE FOR INSERT TO SESSION_USER WITH CHECK (false);
CREATE POLICY org_root_write_update ON public_media_receipt AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (false) WITH CHECK (false);
CREATE POLICY org_root_write_delete ON public_media_receipt AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (false);

-- Receipt identity, generation and terminal decisions are immutable. The only progression of
-- a committed Guest receipt is revocation or compensation with the independently proven row.
CREATE FUNCTION kn_public_media_receipt_fence() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' THEN RAISE EXCEPTION 'public media receipt is a tombstone'; END IF;
    IF ROW(NEW.id,NEW.tenant_id,NEW.upload_id,NEW.attachment_id,NEW.public_id,NEW.collection_id,NEW.media_record_id,NEW.catalog_collection_id,NEW.catalog_reference_field_id,NEW.catalog_record_id,NEW.source_jti,NEW.source_body_sha256,NEW.origin,NEW.owner_user_id,NEW.policy_generation,NEW.publication_generation,NEW.intake_generation,NEW.authorization_generation,NEW.upload_expires_at,NEW.reservation_expires_at,NEW.original_size,NEW.original_sha256,NEW.original_content_type)
       IS DISTINCT FROM ROW(OLD.id,OLD.tenant_id,OLD.upload_id,OLD.attachment_id,OLD.public_id,OLD.collection_id,OLD.media_record_id,OLD.catalog_collection_id,OLD.catalog_reference_field_id,OLD.catalog_record_id,OLD.source_jti,OLD.source_body_sha256,OLD.origin,OLD.owner_user_id,OLD.policy_generation,OLD.publication_generation,OLD.intake_generation,OLD.authorization_generation,OLD.upload_expires_at,OLD.reservation_expires_at,OLD.original_size,OLD.original_sha256,OLD.original_content_type)
       OR (OLD.verified_etag IS NOT NULL AND NEW.verified_etag IS DISTINCT FROM OLD.verified_etag)
       OR (OLD.committed_row_digest IS NOT NULL AND NEW.committed_row_digest IS DISTINCT FROM OLD.committed_row_digest)
       OR (OLD.committed_row_revision IS NOT NULL AND NEW.committed_row_revision IS DISTINCT FROM OLD.committed_row_revision)
       OR NOT (NEW.state=OLD.state OR (OLD.state='RESERVED' AND NEW.state IN ('COMMITTED','CANCELLED','REJECTED'))
          OR (OLD.state='AWAITING_APPROVAL' AND NEW.state IN ('AUTHORIZED','REJECTED','CANCELLED','REVOKED'))
          OR (OLD.state IN ('COMMITTED','AUTHORIZED') AND NEW.state='REVOKED')
          OR (OLD.state IN ('COMMITTED','REVOKED') AND NEW.state='COMPENSATED' AND OLD.origin='GUEST')) THEN
        RAISE EXCEPTION 'public media receipt identity or terminal state changed';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER public_media_receipt_fence BEFORE UPDATE OR DELETE ON public_media_receipt
    FOR EACH ROW EXECUTE FUNCTION kn_public_media_receipt_fence();
