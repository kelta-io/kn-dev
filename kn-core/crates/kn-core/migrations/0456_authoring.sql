-- Kelta Next core schema 0456 (kn-dev specs p8/45 and p6/18 part B): a mail designed from blocks, and a
-- form designed as a layout in place of an uploaded PDF.

-- R27: a template has a body or html, never both; with a body the plain part is made from the same blocks.
ALTER TABLE message_template
    ADD COLUMN body jsonb CHECK (body IS NULL OR jsonb_typeof(body) = 'object'),
    ALTER COLUMN html DROP NOT NULL,
    ADD CONSTRAINT message_template_one_source CHECK (num_nonnulls(body, html) = 1),
    ADD CONSTRAINT message_template_derived_text CHECK (body IS NULL OR text IS NULL);

-- p6/18 R12: a form has a PDF or a layout, never both.
ALTER TABLE form_template
    ADD COLUMN layout jsonb CHECK (layout IS NULL OR jsonb_typeof(layout) = 'object'),
    ALTER COLUMN source DROP NOT NULL,
    ADD CONSTRAINT form_template_one_source CHECK (num_nonnulls(source, layout) = 1);

-- p6/18 R17: what the save of a layout drew, which the first start of a version copies. Derived: no answer and
-- no record's value is in it, so it is not sealed, and no config read or export shows it.
CREATE TABLE form_template_drawing (
    template_id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    source bytea NOT NULL,
    -- Every answer box in points from the top left of its page, by its node's JSON pointer.
    places jsonb NOT NULL CHECK (jsonb_typeof(places) = 'array'),
    pages jsonb NOT NULL CHECK (jsonb_typeof(pages) = 'array'),
    -- SHA-256 of the render request, its images and theme colours included (R20).
    request_sha256 text NOT NULL CHECK (request_sha256 ~ '^[0-9a-f]{64}$'),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, template_id),
    FOREIGN KEY (tenant_id, template_id) REFERENCES form_template (tenant_id, id) ON DELETE CASCADE
);
ALTER TABLE form_template_drawing ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY form_template_drawing FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON form_template_drawing FOR ALL
    USING (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
    WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
