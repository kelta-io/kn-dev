-- Kelta Next core schema 0054 (spec p3/06 C11, C12): record tools.
--
-- `collection.flow_access` is the `collections` attribute `flowAccess`: which record tools of a
-- flow may use the collection's records (`write`, `read` or `none`). A user collection's row
-- without one reads as `write`; a system collection's runtime value is its package's, and the
-- loader writes it into the row.
--
-- `data_record_version.flow_run` and `record_version.flow_run` are the flow run whose record tool
-- wrote the version (its `changeSource` is `WORKFLOW`): the `flowRun` relationship of a
-- `record-versions` resource. No foreign key: a version outlives its run's retention (spec p3/04).

ALTER TABLE collection ADD COLUMN flow_access text;
ALTER TABLE data_record_version ADD COLUMN flow_run uuid;
ALTER TABLE record_version ADD COLUMN flow_run uuid;
