-- Read the same applied contract as _columns through the caller's tenant and org-node RLS.
CREATE VIEW analytics_column_catalog WITH (security_invoker = true) AS
    SELECT md5(applied.id::text || '/' || (view_row.value->>'name') || '/' || (column_row.value->>'name'))::uuid AS id,
        applied.tenant_id, applied.org_node_id, applied.name AS declaration, applied.version,
        view_row.value->>'name' AS view_name, column_row.value->>'name' AS column_name,
        column_row.ordinality::integer AS ordinal, column_row.value->>'data_type' AS data_type,
        column_row.value->>'classification' AS classification, column_row.value->>'redaction' AS redaction,
        column_row.value->>'description' AS description,
        applied.created_at, applied.created_by, applied.updated_at, applied.updated_by
    FROM analytics_schema_applied AS applied
    CROSS JOIN LATERAL jsonb_array_elements(applied.contract->'views') AS view_row
    CROSS JOIN LATERAL jsonb_array_elements(view_row.value->'columns') WITH ORDINALITY AS column_row;

DO $$
BEGIN
    EXECUTE format('REVOKE INSERT, UPDATE, DELETE ON analytics_column_catalog FROM %I', session_user);
END
$$;
