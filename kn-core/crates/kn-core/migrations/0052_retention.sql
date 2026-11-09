-- Kelta Next core schema 0052 (spec p3/04): the retention job types.
--
-- Each retention type selects its oldest rows through an index on the age column it compares
-- (C4). `job_run_finished` (0050), `record_version_by_time` (0035) and
-- `audit_event_tenant_occurred` (0021) already serve theirs; these three are new.
-- `audit_event.payload_bytes` records the bytes the audit writer charged the tenant's
-- `audit_storage_usage` for the entry, so the audit sweep lowers the usage by exactly that (C10);
-- a row stored before this column existed is NULL, and the sweep counts it from its details.

CREATE INDEX data_record_version_created ON data_record_version (tenant_id, created_at, id);

CREATE INDEX personal_access_token_ended ON personal_access_token (tenant_id, (least(revoked_at, expires_at)), id);

CREATE INDEX quota_usage_period ON quota_usage (tenant_id, period_start, id);

ALTER TABLE audit_event ADD COLUMN payload_bytes bigint CHECK (payload_bytes >= 0);
