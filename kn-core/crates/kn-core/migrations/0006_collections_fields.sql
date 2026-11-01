-- Collections and fields (spec p1/07). Contract: docs/schema.md.

-- Every tenant data schema (`t_` and the tenant id's hex) is created by the DDL engine as
-- kn_platform, on first use; the app role reaches its user tables without a per-schema grant
-- (storage contract, item 1). Table DML comes from 0001's default privileges.
DO $$
BEGIN
    EXECUTE format('ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT USAGE ON SCHEMAS TO %I', session_user);
END
$$;

-- Two fields of a collection never share a column, active or not (C7). Names are unique already
-- (0003).
ALTER TABLE field
    ADD CONSTRAINT field_tenant_id_collection_id_column_name_key UNIQUE (tenant_id, collection_id, column_name);

-- The last transaction that counted in `current_version` (storage contract, item 10): a
-- definition change adds 1 once per transaction, and the transaction that creates a collection
-- counts as that one. Not a field of `collections`: the API never shows it.
ALTER TABLE collection ADD COLUMN definition_xact xid8;
