-- Kelta Next core schema 0065 (kn-dev spec p3/12 C7): a run serves `flowDisplayName`, the
-- `displayName` of the flow version it pinned, else its `flowName`, so a record's timeline names
-- the flow as its admin titled it without reading the flow (which needs MANAGE_WORKFLOWS). It is
-- written once, when the run is created, and never changes: a later rename of the flow is a new
-- version, which later runs pin. Existing runs take it from their pinned version's snapshot.
ALTER TABLE flow_run ADD COLUMN flow_display_name text;
UPDATE flow_run r SET flow_display_name = COALESCE(
    (SELECT v.snapshot->>'displayName'
       FROM record_version v
       JOIN collection c ON c.tenant_id = v.tenant_id AND c.id = v.collection_id
      WHERE v.tenant_id = r.tenant_id AND c.name = 'flows'
        AND v.record_id = r.flow_id AND v.version_number = r.flow_version),
    r.flow_name);
ALTER TABLE flow_run ALTER COLUMN flow_display_name SET NOT NULL;
