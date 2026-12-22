-- Kn-dev spec p8/26: list selection, bulk record actions and export.
--
-- R8: a record action is of a record's page (`record`) or of a list's bar (`selection`).
ALTER TABLE ui_record_action
    ADD COLUMN scope text NOT NULL DEFAULT 'record' CHECK (scope IN ('record', 'selection'));

-- R13: a bulk job's rows may come from a selection, running one admin-defined action. `action` is
-- the `ui-record-actions` name, `source_kind` is `ids` or `query`, and `action_config` is the
-- action's `{kind, set | flow, label}` frozen at create (the job runs what was confirmed even if
-- the action row changes). A selection job has no file: its `format` is `selection`.
ALTER TABLE bulk_job DROP CONSTRAINT bulk_job_operation_check;
ALTER TABLE bulk_job ADD CONSTRAINT bulk_job_operation_check
    CHECK (operation IN ('insert', 'update', 'upsert', 'delete', 'flow'));
ALTER TABLE bulk_job DROP CONSTRAINT bulk_job_format_check;
ALTER TABLE bulk_job ADD CONSTRAINT bulk_job_format_check
    CHECK (format IN ('csv', 'json', 'xlsx', 'selection'));
ALTER TABLE bulk_job
    ADD COLUMN action text,
    ADD COLUMN source_kind text CHECK (source_kind IN ('ids', 'query')),
    ADD COLUMN action_config jsonb,
    ADD CONSTRAINT bulk_job_source_check CHECK ((source_kind IS NULL) = (action IS NULL));

-- R19: a flow row's result is `launched`, with the run it started; a failed row keeps its
-- record id (R11). The version (ETag) a row had at create sits in the row's cells (R16).
ALTER TABLE bulk_job_result ADD COLUMN run_id uuid;
ALTER TABLE bulk_job_result DROP CONSTRAINT bulk_job_result_action_check;
ALTER TABLE bulk_job_result ADD CONSTRAINT bulk_job_result_action_check
    CHECK (action IN ('created', 'updated', 'deleted', 'launched'));

-- R19: a run a bulk job launched names the job; the member launch cap does not count it.
ALTER TABLE flow_run ADD COLUMN bulk_job_id uuid;
