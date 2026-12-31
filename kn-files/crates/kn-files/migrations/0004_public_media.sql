-- P6/15 private native media state. Public IDs and terminal states remain as tombstones;
-- the original attachment and derivative are separately accounted private objects.
ALTER TABLE files.attachment ALTER COLUMN created_by_id DROP NOT NULL;
ALTER TABLE files.attachment DROP CONSTRAINT attachment_created_by_type_check;
ALTER TABLE files.attachment ADD CONSTRAINT attachment_creator CHECK (
    (created_by_type IN ('user','module') AND created_by_id IS NOT NULL) OR
    (created_by_type = 'guest' AND created_by_id IS NULL));

CREATE TABLE files.public_media_daily (
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    utc_day date NOT NULL,
    attempts bigint NOT NULL CHECK (attempts > 0),
    reserved_bytes bigint NOT NULL DEFAULT 0 CHECK (reserved_bytes >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, collection_id, utc_day)
);

CREATE TABLE files.public_media_intent (
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    upload_id uuid NOT NULL,
    public_id uuid NOT NULL,
    attachment_id uuid NOT NULL,
    receipt_id uuid,
    collection_id uuid NOT NULL,
    collection text NOT NULL CHECK (char_length(collection) BETWEEN 1 AND 100),
    catalog_collection_id uuid NOT NULL,
    catalog_record_id uuid NOT NULL,
    media_record text CHECK (char_length(media_record) BETWEEN 1 AND 64),
    origin text NOT NULL CHECK (origin IN ('guest','member')),
    member_id uuid,
    state text NOT NULL CHECK (state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING','PUBLISHED','CANCELLED','REJECTED','REVOKED','COMPENSATED')),
    policy_revision jsonb NOT NULL CHECK (jsonb_typeof(policy_revision) = 'object'),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    caption text CHECK (char_length(caption) <= 280),
    original_size bigint NOT NULL CHECK (original_size BETWEEN 1 AND 26214400),
    original_type text NOT NULL CHECK (original_type IN ('image/png','image/jpeg','image/gif','image/webp')),
    original_digest text NOT NULL CHECK (original_digest ~ '^[0-9a-f]{64}$'),
    original_etag text CHECK (char_length(original_etag) BETWEEN 1 AND 255),
    reserved_original_bytes bigint NOT NULL CHECK (reserved_original_bytes IN (0, original_size)),
    completion_digest bytea CHECK (octet_length(completion_digest) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    upload_expires_at timestamptz NOT NULL,
    review_expires_at timestamptz NOT NULL,
    derivative_reserved_at timestamptz,
    core_reconciled boolean NOT NULL DEFAULT false,
    checked_at timestamptz,
    derivative_size bigint NOT NULL DEFAULT 0 CHECK (derivative_size BETWEEN 0 AND 26214400),
    derivative_type text CHECK (derivative_type IN ('image/png','image/jpeg','image/gif','image/webp')),
    derivative_digest text CHECK (derivative_digest ~ '^[0-9a-f]{64}$'),
    derivative_etag text CHECK (char_length(derivative_etag) BETWEEN 1 AND 255),
    ever_published boolean NOT NULL DEFAULT false,
    PRIMARY KEY (tenant_id, upload_id),
    UNIQUE (tenant_id, public_id),
    UNIQUE (tenant_id, receipt_id),
    CHECK ((origin = 'guest' AND member_id IS NULL) OR (origin = 'member' AND member_id IS NOT NULL AND completion_digest IS NULL)),
    CHECK (review_expires_at >= upload_expires_at),
    CHECK (state <> 'PUBLISHED' OR (ever_published AND receipt_id IS NOT NULL AND media_record IS NOT NULL AND original_etag IS NOT NULL AND derivative_size > 0 AND derivative_etag IS NOT NULL AND derivative_digest IS NOT NULL AND derivative_type IS NOT NULL))
);
CREATE UNIQUE INDEX public_media_live_attachment ON files.public_media_intent (tenant_id, attachment_id)
    WHERE state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING','PUBLISHED');
CREATE UNIQUE INDEX public_media_live_parent_slot ON files.public_media_intent (tenant_id, collection_id, media_record)
    WHERE media_record IS NOT NULL AND state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING','PUBLISHED');
CREATE INDEX public_media_pending ON files.public_media_intent (tenant_id, collection_id, review_expires_at)
    WHERE state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING');

CREATE TABLE files.public_media_publication (
    tenant_id uuid NOT NULL REFERENCES public.tenant(id) ON DELETE RESTRICT,
    public_id uuid NOT NULL,
    upload_id uuid NOT NULL,
    receipt_id uuid NOT NULL,
    attachment_id uuid NOT NULL,
    collection_id uuid NOT NULL,
    catalog_record_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    published_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    revoked_at timestamptz,
    PRIMARY KEY (tenant_id, public_id),
    UNIQUE (tenant_id, upload_id),
    FOREIGN KEY (tenant_id, upload_id) REFERENCES files.public_media_intent(tenant_id, upload_id) ON DELETE RESTRICT
);
CREATE INDEX public_media_gallery ON files.public_media_publication(tenant_id, collection_id, catalog_record_id, published_at, public_id)
    WHERE revoked_at IS NULL;

DO $$
DECLARE tab text;
BEGIN
    FOREACH tab IN ARRAY ARRAY['public_media_daily','public_media_intent','public_media_publication'] LOOP
        EXECUTE format('ALTER TABLE files.%I ENABLE ROW LEVEL SECURITY', tab);
        EXECUTE format('ALTER TABLE ONLY files.%I FORCE ROW LEVEL SECURITY', tab);
        EXECUTE format('CREATE POLICY tenant_isolation ON files.%I FOR ALL USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),NULLIF(current_setting(''app.current_tenant_id'',true),'''')::uuid))) WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),NULLIF(current_setting(''app.current_tenant_id'',true),'''')::uuid)))',tab);
    END LOOP;
END $$;

-- Terminal evidence must remain irreversible, including a publication whose bytes are deleted.
CREATE FUNCTION files.public_media_intent_fence() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,files AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN RAISE EXCEPTION 'public media intent is a tombstone'; END IF;
    IF ROW(NEW.tenant_id,NEW.upload_id,NEW.public_id,NEW.attachment_id,NEW.origin,NEW.collection_id,NEW.catalog_collection_id,NEW.catalog_record_id)
       IS DISTINCT FROM ROW(OLD.tenant_id,OLD.upload_id,OLD.public_id,OLD.attachment_id,OLD.origin,OLD.collection_id,OLD.catalog_collection_id,OLD.catalog_record_id)
       OR (OLD.receipt_id IS NOT NULL AND NEW.receipt_id IS DISTINCT FROM OLD.receipt_id)
       OR (OLD.media_record IS NOT NULL AND NEW.media_record IS DISTINCT FROM OLD.media_record)
       OR (OLD.ever_published AND NOT NEW.ever_published)
       OR (OLD.ever_published AND NEW.state='COMPENSATED')
       OR NOT (NEW.state=OLD.state OR (OLD.state='RESERVING' AND NEW.state IN ('PENDING','CANCELLED'))
           OR (OLD.state='PENDING' AND NEW.state IN ('AWAITING_APPROVAL','READY','CANCELLED','REJECTED'))
           OR (OLD.state='AWAITING_APPROVAL' AND NEW.state IN ('COMMITTING','REJECTED','CANCELLED'))
           OR (OLD.state='READY' AND NEW.state IN ('COMMITTING','CANCELLED'))
           OR (OLD.state='COMMITTING' AND NEW.state IN ('PUBLISHED','CANCELLED','REJECTED'))
           OR (OLD.state='PUBLISHED' AND NEW.state='REVOKED')
           OR (OLD.state IN ('CANCELLED','REJECTED') AND NEW.state='COMPENSATED' AND NOT OLD.ever_published)) THEN
        RAISE EXCEPTION 'public media identity or terminal state changed';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER public_media_intent_fence BEFORE UPDATE OR DELETE ON files.public_media_intent
    FOR EACH ROW EXECUTE FUNCTION files.public_media_intent_fence();

CREATE FUNCTION files.public_media_publication_fence() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,files AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN RAISE EXCEPTION 'public media publication is a tombstone'; END IF;
    IF ROW(NEW.tenant_id,NEW.public_id,NEW.upload_id,NEW.receipt_id,NEW.attachment_id,NEW.collection_id,NEW.catalog_record_id,NEW.published_at)
       IS DISTINCT FROM ROW(OLD.tenant_id,OLD.public_id,OLD.upload_id,OLD.receipt_id,OLD.attachment_id,OLD.collection_id,OLD.catalog_record_id,OLD.published_at)
       OR (OLD.revoked_at IS NOT NULL AND NEW.revoked_at IS DISTINCT FROM OLD.revoked_at) THEN
        RAISE EXCEPTION 'public media publication changed';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER public_media_publication_fence BEFORE UPDATE OR DELETE ON files.public_media_publication
    FOR EACH ROW EXECUTE FUNCTION files.public_media_publication_fence();

-- Ordinary private deletion (including a parent deletion or sweep) closes its public link in
-- the same transaction, independently of delivery of the Core receipt reconciliation.
CREATE FUNCTION files.attachment_unpublish() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog,files AS $$
BEGIN
    IF NEW.status = 'DELETING' AND OLD.status <> 'DELETING' THEN
        UPDATE files.public_media_publication SET revoked_at=clock_timestamp()
        WHERE tenant_id=NEW.tenant_id AND attachment_id=NEW.id AND revoked_at IS NULL;
        UPDATE files.public_media_intent SET state=CASE WHEN ever_published THEN 'REVOKED' ELSE 'CANCELLED' END
        WHERE tenant_id=NEW.tenant_id AND attachment_id=NEW.id AND state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING','PUBLISHED');
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER attachment_unpublish AFTER UPDATE OF status ON files.attachment
    FOR EACH ROW EXECUTE FUNCTION files.attachment_unpublish();
