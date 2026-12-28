-- Kelta Next core schema 0441 (kn-dev spec p6/17): form documents. `form_template` is a config
-- type: an official PDF, its fields, rules, signature and writes. `form_template_revision` is one
-- version of it a form was started with (R7), deleted with its last form. `form_document` is one
-- form of one record and one signer; `form_review` its live review and challenge (R16);
-- `form_evidence` what core keeps of a signature (R24). Answers, content, evidence, review PDFs and
-- signed PDFs are sealed under the tenant's data key of purpose `documents` (R31): each `bytea`
-- below named so is the envelope `KD`, version, key id, nonce, ciphertext and tag.

CREATE TABLE form_template (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    key text NOT NULL CHECK (char_length(key) <= 127 AND key ~ '^[a-z][a-z0-9-]{0,62}(\.[a-z][a-z0-9-]{0,62})?$'),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 100),
    description text CHECK (char_length(description) <= 500),
    collection text NOT NULL CHECK (char_length(collection) <= 63),
    active boolean NOT NULL DEFAULT false,
    -- Standard base64; at most documents.forms.max-source-bytes decoded (its cap, 2 MiB, here).
    source text NOT NULL CHECK (octet_length(source) BETWEEN 1 AND 2796204),
    signer text NOT NULL CHECK (char_length(signer) BETWEEN 1 AND 512),
    permission text CHECK (char_length(permission) <= 100),
    read_permission text CHECK (char_length(read_permission) <= 100),
    available_from date,
    available_until date,
    keep_days integer NOT NULL DEFAULT 0 CHECK (keep_days BETWEEN 0 AND 36500),
    file_name jsonb CHECK (file_name IS NULL OR jsonb_typeof(file_name) = 'array'),
    locale jsonb CHECK (locale IS NULL OR jsonb_typeof(locale) = 'object'),
    time_zone jsonb CHECK (time_zone IS NULL OR jsonb_typeof(time_zone) = 'object'),
    fields jsonb NOT NULL CHECK (jsonb_typeof(fields) = 'array'),
    rules jsonb CHECK (rules IS NULL OR jsonb_typeof(rules) = 'array'),
    signature jsonb NOT NULL CHECK (jsonb_typeof(signature) = 'object'),
    run_as text CHECK (char_length(run_as) <= 320),
    writes jsonb CHECK (writes IS NULL OR jsonb_typeof(writes) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, key)
);
CREATE INDEX form_template_collection ON form_template (tenant_id, collection, key);
ALTER TABLE form_template ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY form_template FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON form_template FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE form_template_revision (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    -- The `form_template` row, by id: a key deleted and made again starts at version 1 again.
    template_id uuid NOT NULL,
    template text NOT NULL,
    version integer NOT NULL CHECK (version >= 1),
    -- The template's attributes without `source`.
    definition jsonb NOT NULL CHECK (jsonb_typeof(definition) = 'object'),
    source bytea NOT NULL,
    source_sha256 text NOT NULL CHECK (source_sha256 ~ '^[0-9a-f]{64}$'),
    -- The source drawn by core with no values (R25), and every page's size in points.
    blank bytea NOT NULL,
    pages jsonb NOT NULL CHECK (jsonb_typeof(pages) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, template_id, version)
);
ALTER TABLE form_template_revision ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY form_template_revision FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON form_template_revision FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- A document made from a form (R26): sealed, without a plain digest (R31), kept until (R33).
ALTER TABLE document
    ADD COLUMN kind text NOT NULL DEFAULT 'generated' CHECK (kind IN ('generated', 'form')),
    ADD COLUMN keep_until timestamptz,
    ALTER COLUMN sha256 DROP NOT NULL,
    DROP CONSTRAINT document_generated_via_check,
    ADD CONSTRAINT document_generated_via_check CHECK (generated_via IN ('api', 'flow', 'form')),
    ADD CONSTRAINT document_form_kind CHECK ((kind = 'form') = (generated_via = 'form')),
    ADD CONSTRAINT document_form_digest CHECK ((kind = 'form') = (sha256 IS NULL));
CREATE INDEX document_kept ON document (tenant_id, keep_until) WHERE keep_until IS NOT NULL;
ALTER TABLE document_content
    ALTER COLUMN pdf DROP NOT NULL,
    ADD COLUMN sealed bytea CHECK (octet_length(sealed) >= 47),
    ADD CONSTRAINT document_content_one_form CHECK (num_nonnulls(pdf, sealed) = 1);

CREATE TABLE form_document (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    org_node_id uuid NOT NULL,
    revision_id uuid NOT NULL,
    template_id uuid NOT NULL,
    template text NOT NULL,
    template_version integer NOT NULL CHECK (template_version >= 1),
    label text NOT NULL,
    collection text NOT NULL,
    record uuid NOT NULL,
    signer uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('draft', 'in-review', 'signed')),
    -- The `ETag`: raised by every write.
    revision integer NOT NULL DEFAULT 1 CHECK (revision >= 1),
    answers bytea NOT NULL CHECK (octet_length(answers) >= 47),
    started_by uuid NOT NULL,
    actor_via uuid,
    started_via text NOT NULL CHECK (started_via IN ('api', 'flow')),
    flow_run uuid,
    -- The signer's last audited open (R30).
    opened_at timestamptz,
    signed_at timestamptz,
    document_id uuid,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    CHECK ((started_via = 'flow') = (flow_run IS NOT NULL)),
    CHECK ((status = 'signed') = (signed_at IS NOT NULL)),
    CHECK ((status = 'signed') = (document_id IS NOT NULL)),
    FOREIGN KEY (tenant_id, revision_id) REFERENCES form_template_revision (tenant_id, id) ON DELETE RESTRICT,
    -- R34: a signed form goes with its document.
    FOREIGN KEY (tenant_id, document_id) REFERENCES document (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, document_id)
);
-- R10: one open form per template, record and signer.
CREATE UNIQUE INDEX form_document_open ON form_document (tenant_id, template, collection, record, signer)
    WHERE status <> 'signed';
CREATE INDEX form_document_record_list ON form_document (tenant_id, collection, record, created_at DESC, id DESC);
CREATE INDEX form_document_signer_list ON form_document (tenant_id, signer, created_at DESC, id DESC);
CREATE INDEX form_document_revision ON form_document (tenant_id, revision_id);
CREATE INDEX form_document_untouched ON form_document (tenant_id, updated_at, id) WHERE status <> 'signed';
CREATE INDEX no_form_document ON form_document (tenant_id, org_node_id, created_at, id);
ALTER TABLE form_document ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY form_document FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON form_document FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
CREATE POLICY org_node_reach ON public.form_document AS RESTRICTIVE FOR ALL TO SESSION_USER
    USING (((EXISTS ( SELECT 1 FROM org_node_closure c WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (c.ancestor_id = (NULLIF(current_setting('app.current_org_node'::text, true), ''::text))::uuid) AND (c.descendant_id = form_document.org_node_id)))) OR (org_node_id IN ( SELECT c.descendant_id FROM (org_node_closure c JOIN org_assignment_node x ON (((x.tenant_id = c.tenant_id) AND (x.node_id = c.ancestor_id)))) WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (x.assignment_id = ( SELECT (NULLIF(current_setting('app.current_org_assignment'::text, true), ''::text))::uuid AS "nullif")) AND ((x.expires_at IS NULL) OR (x.expires_at > now())) AND (NOT (EXISTS ( SELECT 1 FROM (org_node_closure k JOIN org_node s ON (((s.tenant_id = k.tenant_id) AND (s.id = k.ancestor_id)))) WHERE ((k.tenant_id = c.tenant_id) AND (k.descendant_id = x.node_id) AND (s.status = 'SUSPENDED'::text))))))))))
    WITH CHECK (((EXISTS ( SELECT 1 FROM org_node_closure c WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (c.ancestor_id = ( SELECT (NULLIF(current_setting('app.current_org_node'::text, true), ''::text))::uuid AS "nullif")) AND (c.descendant_id = form_document.org_node_id)))) OR (org_node_id IN ( SELECT c.descendant_id FROM (org_node_closure c JOIN org_assignment_node x ON (((x.tenant_id = c.tenant_id) AND (x.node_id = c.ancestor_id)))) WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (x.assignment_id = ( SELECT (NULLIF(current_setting('app.current_org_assignment'::text, true), ''::text))::uuid AS "nullif")) AND (x.access = 'write'::text) AND ((x.expires_at IS NULL) OR (x.expires_at > now())) AND (NOT (EXISTS ( SELECT 1 FROM (org_node_closure k JOIN org_node s ON (((s.tenant_id = k.tenant_id) AND (s.id = k.ancestor_id)))) WHERE ((k.tenant_id = c.tenant_id) AND (k.descendant_id = x.node_id) AND (s.status = 'SUSPENDED'::text))))))))));
CREATE POLICY org_node_reach_update ON public.form_document AS RESTRICTIVE FOR UPDATE TO SESSION_USER
    USING (((EXISTS ( SELECT 1 FROM org_node_closure c WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (c.ancestor_id = (NULLIF(current_setting('app.current_org_node'::text, true), ''::text))::uuid) AND (c.descendant_id = form_document.org_node_id)))) OR (org_node_id IN ( SELECT c.descendant_id FROM (org_node_closure c JOIN org_assignment_node x ON (((x.tenant_id = c.tenant_id) AND (x.node_id = c.ancestor_id)))) WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (x.assignment_id = ( SELECT (NULLIF(current_setting('app.current_org_assignment'::text, true), ''::text))::uuid AS "nullif")) AND (x.access = 'write'::text) AND ((x.expires_at IS NULL) OR (x.expires_at > now())) AND (NOT (EXISTS ( SELECT 1 FROM (org_node_closure k JOIN org_node s ON (((s.tenant_id = k.tenant_id) AND (s.id = k.ancestor_id)))) WHERE ((k.tenant_id = c.tenant_id) AND (k.descendant_id = x.node_id) AND (s.status = 'SUSPENDED'::text))))))))));
CREATE POLICY org_node_reach_delete ON public.form_document AS RESTRICTIVE FOR DELETE TO SESSION_USER
    USING (((org_node_id IN ( SELECT c.descendant_id FROM org_node_closure c WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (c.ancestor_id = ( SELECT (NULLIF(current_setting('app.current_org_node'::text, true), ''::text))::uuid AS "nullif"))))) OR (org_node_id IN ( SELECT c.descendant_id FROM (org_node_closure c JOIN org_assignment_node x ON (((x.tenant_id = c.tenant_id) AND (x.node_id = c.ancestor_id)))) WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (x.assignment_id = ( SELECT (NULLIF(current_setting('app.current_org_assignment'::text, true), ''::text))::uuid AS "nullif")) AND (x.access = 'write'::text) AND ((x.expires_at IS NULL) OR (x.expires_at > now())) AND (NOT (EXISTS ( SELECT 1 FROM (org_node_closure k JOIN org_node s ON (((s.tenant_id = k.tenant_id) AND (s.id = k.ancestor_id)))) WHERE ((k.tenant_id = c.tenant_id) AND (k.descendant_id = x.node_id) AND (s.status = 'SUSPENDED'::text))))))))));
CREATE POLICY org_node_root_insert ON public.form_document AS RESTRICTIVE FOR INSERT TO kn_org_root
    WITH CHECK ((EXISTS ( SELECT 1 FROM org_node_closure c WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (c.ancestor_id = ( SELECT (NULLIF(current_setting('app.current_org_node'::text, true), ''::text))::uuid AS "nullif")) AND (c.descendant_id = form_document.org_node_id)))));
CREATE POLICY org_node_root_update ON public.form_document AS RESTRICTIVE FOR UPDATE TO kn_org_root
    USING (true)
    WITH CHECK ((EXISTS ( SELECT 1 FROM org_node_closure c WHERE ((c.tenant_id = ( SELECT COALESCE(kn_pinned_tenant(), (NULLIF(current_setting('app.current_tenant_id'::text, true), ''::text))::uuid) AS "coalesce")) AND (c.ancestor_id = ( SELECT (NULLIF(current_setting('app.current_org_node'::text, true), ''::text))::uuid AS "nullif")) AND (c.descendant_id = form_document.org_node_id)))));
CREATE TRIGGER kn_org_node_frozen BEFORE INSERT OR UPDATE OR DELETE ON form_document
    FOR EACH ROW EXECUTE FUNCTION kn_org_node_frozen();

-- R7: a revision goes with its last form, whatever deletes the form (a document's cascade, a
-- record's delete, retention, a purge). SECURITY DEFINER (owned by kn_platform): a caller bound
-- below the root does not see the other nodes' forms, and would take a revision they still use.
-- The revision's row is locked first, so a start that is reusing it finishes before the count.
CREATE FUNCTION kn_form_revision_unused() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM 1 FROM public.form_template_revision r
     WHERE r.tenant_id = OLD.tenant_id AND r.id = OLD.revision_id FOR UPDATE;
    DELETE FROM public.form_template_revision r
     WHERE r.tenant_id = OLD.tenant_id AND r.id = OLD.revision_id
       AND NOT EXISTS (SELECT 1 FROM public.form_document f
                        WHERE f.tenant_id = r.tenant_id AND f.revision_id = r.id);
    RETURN NULL;
END;
$$;
REVOKE ALL ON FUNCTION kn_form_revision_unused() FROM PUBLIC;
CREATE TRIGGER form_document_revision_unused AFTER DELETE ON form_document
    FOR EACH ROW EXECUTE FUNCTION kn_form_revision_unused();

CREATE TABLE form_review (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    form_document_id uuid NOT NULL,
    -- SHA-256 of the 32 random bytes answered once (R16).
    challenge_hash bytea NOT NULL CHECK (octet_length(challenge_hash) = 32),
    content_digest text NOT NULL CHECK (content_digest ~ '^[0-9a-f]{64}$'),
    content bytea NOT NULL CHECK (octet_length(content) >= 47),
    pdf bytea NOT NULL CHECK (octet_length(pdf) >= 47),
    page_count integer NOT NULL CHECK (page_count >= 1),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, form_document_id) REFERENCES form_document (tenant_id, id) ON DELETE CASCADE,
    -- A new review ends the older one.
    UNIQUE (tenant_id, form_document_id)
);
ALTER TABLE form_review ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY form_review FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON form_review FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

CREATE TABLE form_evidence (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    form_document_id uuid NOT NULL,
    -- R24: a repeat of the request that signed is known by these three and the signer.
    review_id uuid NOT NULL,
    challenge_hash bytea NOT NULL CHECK (octet_length(challenge_hash) = 32),
    signer uuid NOT NULL,
    method text NOT NULL CHECK (method IN ('typed', 'drawn')),
    -- The connected app's client id; null for a browser session.
    app text,
    content_digest text NOT NULL CHECK (content_digest ~ '^[0-9a-f]{64}$'),
    signed_at timestamptz NOT NULL,
    -- The content, the typed name, the drawn image and the signed PDF's SHA-256.
    evidence bytea NOT NULL CHECK (octet_length(evidence) >= 47),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, form_document_id) REFERENCES form_document (tenant_id, id) ON DELETE CASCADE,
    UNIQUE (tenant_id, form_document_id),
    UNIQUE (tenant_id, review_id)
);
ALTER TABLE form_evidence ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY form_evidence FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON form_evidence FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));

-- R18: a person may review and sign in this app.
ALTER TABLE connected_app ADD COLUMN signs_documents boolean NOT NULL DEFAULT false;
