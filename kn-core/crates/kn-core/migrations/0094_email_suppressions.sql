-- Kelta Next core schema 0094 (kn-dev spec p5/13 C1, C2): the email suppression list, and
-- whether a message template is transactional.
--
-- `email_suppression` (`email-suppressions`) holds the addresses mail is no longer sent to. The
-- address is lower case (the collection's pattern), so the unique index is case-blind in effect:
-- one entry per address, and a race between two writers of one address answers the generic `409`.
--
-- `message_template.transactional`: a message is bulk exactly when the variant it renders is
-- `false`. Every existing variant stays transactional.

CREATE TABLE email_suppression (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    address text NOT NULL CHECK (char_length(address) <= 254 AND address !~ '[A-Z]'),
    reason text NOT NULL DEFAULT 'MANUAL' CHECK (reason IN ('UNSUBSCRIBE', 'BOUNCE', 'COMPLAINT', 'MANUAL')),
    message text CHECK (char_length(message) <= 36),
    feedback_id text CHECK (char_length(feedback_id) <= 200),
    detail text CHECK (char_length(detail) <= 100),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id)
);
CREATE UNIQUE INDEX email_suppression_tenant_id_address_key ON email_suppression (tenant_id, address);

ALTER TABLE email_suppression ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY email_suppression FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON email_suppression FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

ALTER TABLE message_template ADD COLUMN transactional boolean NOT NULL DEFAULT true;
