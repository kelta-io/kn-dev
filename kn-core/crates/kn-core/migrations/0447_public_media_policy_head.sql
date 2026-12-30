-- P6/15 B2: private durable media policy epochs. A disabled or removed binding is a tombstone,
-- so removing and recreating the exact same setting cannot revive an old receipt. Policy epoch
-- covers uncommitted intents; publication epoch advances on structural or read withdrawal.
CREATE TABLE public_media_policy_head (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    collection_id uuid NOT NULL,
    catalog_collection_id uuid NOT NULL,
    catalog_reference_field_id uuid NOT NULL,
    configuration_digest bytea NOT NULL CHECK (octet_length(configuration_digest) = 32),
    intake_digest bytea NOT NULL CHECK (octet_length(intake_digest) = 32),
    present boolean NOT NULL,
    guest_read_enabled boolean NOT NULL,
    generation bigint NOT NULL CHECK (generation BETWEEN 1 AND 9007199254740991),
    publication_generation bigint NOT NULL CHECK (publication_generation BETWEEN 1 AND generation),
    intake_generation bigint NOT NULL CHECK (intake_generation BETWEEN 1 AND generation),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, collection_id),
    CHECK (present OR NOT guest_read_enabled)
);
ALTER TABLE public_media_policy_head ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY public_media_policy_head FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public_media_policy_head FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_root_write_insert ON public_media_policy_head AS RESTRICTIVE FOR INSERT TO SESSION_USER WITH CHECK (false);
CREATE POLICY org_root_write_update ON public_media_policy_head AS RESTRICTIVE FOR UPDATE TO SESSION_USER USING (false) WITH CHECK (false);
CREATE POLICY org_root_write_delete ON public_media_policy_head AS RESTRICTIVE FOR DELETE TO SESSION_USER USING (false);
