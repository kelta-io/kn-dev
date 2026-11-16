-- Kelta Next core schema 0028 (spec p2/27): rollup and auto-number fields.
-- `auto_number_counter` holds the last number of each auto-number field. It has no foreign key to
-- `field`: this state is on the data side, written in the record's transaction (spec p8/01 seam S2).
ALTER TABLE field DROP COLUMN auto_number_sequence_name;
ALTER TABLE field ADD COLUMN rollup jsonb;
ALTER TABLE field ADD COLUMN auto_number jsonb;

CREATE TABLE auto_number_counter (
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    field_id uuid NOT NULL,
    last_value bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, field_id)
);
ALTER TABLE auto_number_counter ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY auto_number_counter FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON auto_number_counter FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));
