-- Kelta Next core schema 0023 (spec p2/29): declarative views and the heads of a view's admission
-- inputs. `ui_view` is the `ui-views` collection. `ui_input_head` is the one global head G (the
-- `ui.views.*` definitions and platform values), `ui_input_tenant_head` a tenant's catalog and
-- limit generations C and L. Triggers advance them once per transaction, in the writer's own
-- transaction, so no writer can change an input and leave its head behind.
CREATE TABLE ui_view (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    display_name text NOT NULL,
    description text,
    active boolean NOT NULL DEFAULT true,
    published boolean NOT NULL DEFAULT false,
    required_permission text,
    -- No CHECK: any value but exactly `app` reads as setup (spec p2/41), so a row changed by SQL
    -- fails closed instead of refusing the edit.
    area text NOT NULL DEFAULT 'app',
    definition jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid,
    updated_at timestamptz NOT NULL,
    updated_by uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);
ALTER TABLE ui_view ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_view FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_view FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

-- `setup` when the component's code is the setup bundle's (spec p2/29 → VIEW_SETUP_CODE).
ALTER TABLE component ADD COLUMN bundle text CHECK (bundle IN ('setup'));

-- The one global row. Read only by the fixed observation of a view preparation.
CREATE TABLE ui_input_head (
    id uuid PRIMARY KEY,
    incarnation uuid NOT NULL,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision BETWEEN 1 AND 9007199254740991),
    schema_epoch integer NOT NULL DEFAULT 1 CHECK (schema_epoch BETWEEN 1 AND 65535),
    last_xid xid8,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX ui_input_head_one_row ON ui_input_head ((true));
INSERT INTO ui_input_head (id, incarnation) VALUES (gen_random_uuid(), gen_random_uuid());
ALTER TABLE ui_input_head ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_input_head FORCE ROW LEVEL SECURITY;

CREATE TABLE ui_input_tenant_head (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    incarnation uuid NOT NULL,
    catalog_generation bigint NOT NULL DEFAULT 1 CHECK (catalog_generation BETWEEN 1 AND 9007199254740991),
    limit_generation bigint NOT NULL DEFAULT 1 CHECK (limit_generation BETWEEN 1 AND 9007199254740991),
    catalog_xid xid8,
    limit_xid xid8,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id),
    CHECK (id = tenant_id)
);
ALTER TABLE ui_input_tenant_head ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY ui_input_tenant_head FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ui_input_tenant_head FOR ALL
    USING (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))
    WITH CHECK (tenant_id = COALESCE((SELECT kn_pinned_tenant()),
                                     NULLIF(current_setting('app.current_tenant_id', true), '')::uuid));

INSERT INTO ui_input_tenant_head (id, tenant_id, incarnation)
    SELECT id, id, gen_random_uuid() FROM tenant;
CREATE FUNCTION initialize_ui_input_tenant_head() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO ui_input_tenant_head (id, tenant_id, incarnation) VALUES (NEW.id, NEW.id, gen_random_uuid());
    RETURN NEW;
END
$$;
CREATE TRIGGER tenant_ui_input_head AFTER INSERT ON tenant
    FOR EACH ROW EXECUTE FUNCTION initialize_ui_input_tenant_head();

-- A locked row UPDATE serializes writers through commit; the xid only records whether this
-- transaction has already advanced the head, as `authz_revision.last_xid` does.
CREATE FUNCTION advance_ui_catalog() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    tenant uuid := CASE TG_OP WHEN 'DELETE' THEN OLD.tenant_id ELSE NEW.tenant_id END;
BEGIN
    UPDATE ui_input_tenant_head
       SET catalog_generation = catalog_generation + 1, catalog_xid = pg_current_xact_id()
     WHERE tenant_id = tenant AND catalog_xid IS DISTINCT FROM pg_current_xact_id();
    RETURN NULL;
END
$$;
CREATE TRIGGER component_ui_catalog AFTER INSERT OR UPDATE OR DELETE ON component
    FOR EACH ROW EXECUTE FUNCTION advance_ui_catalog();

CREATE FUNCTION advance_ui_limits() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    tenant uuid := CASE TG_OP WHEN 'DELETE' THEN OLD.tenant_id ELSE NEW.tenant_id END;
    setting text := CASE TG_OP WHEN 'DELETE' THEN OLD.key ELSE NEW.key END;
BEGIN
    IF setting LIKE 'ui.views.%' THEN
        UPDATE ui_input_tenant_head
           SET limit_generation = limit_generation + 1, limit_xid = pg_current_xact_id()
         WHERE tenant_id = tenant AND limit_xid IS DISTINCT FROM pg_current_xact_id();
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER setting_value_ui_limits AFTER INSERT OR UPDATE OR DELETE ON setting_value
    FOR EACH ROW EXECUTE FUNCTION advance_ui_limits();

CREATE FUNCTION advance_ui_input() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    setting text := CASE TG_OP WHEN 'DELETE' THEN OLD.key ELSE NEW.key END;
BEGIN
    IF setting LIKE 'ui.views.%' THEN
        UPDATE ui_input_head
           SET revision = revision + 1, last_xid = pg_current_xact_id()
         WHERE last_xid IS DISTINCT FROM pg_current_xact_id();
    END IF;
    RETURN NULL;
END
$$;
CREATE TRIGGER setting_platform_value_ui_input AFTER INSERT OR UPDATE OR DELETE ON setting_platform_value
    FOR EACH ROW EXECUTE FUNCTION advance_ui_input();
CREATE TRIGGER setting_definition_ui_input AFTER INSERT OR UPDATE OR DELETE ON setting_definition
    FOR EACH ROW EXECUTE FUNCTION advance_ui_input();
