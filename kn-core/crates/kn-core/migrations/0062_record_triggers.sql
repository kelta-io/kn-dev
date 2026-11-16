-- Record triggers (kn-dev spec p3/07): flows started by record changes on `KELTA_RECORDS`.
--
-- A run names the record it ran against (C8): `record_collection` and `record_id`, the
-- polymorphic `record` relationship, with no foreign key, so it stays when the record is
-- deleted. `record_state` keeps the run state's `$.record` and `$.trigger` as they started, so a
-- full retry runs on the same values (C8, spec p3/03 C13); it is never served. The consumer reads
-- a tenant's active record flows on a collection through `flow_record_trigger`, with no cache
-- (C3); the record timeline lists a record's runs through `flow_run_record`.

ALTER TABLE flow_run
    ADD COLUMN record_collection text CHECK (char_length(record_collection) BETWEEN 1 AND 100),
    ADD COLUMN record_id uuid,
    ADD COLUMN record_state jsonb CHECK (record_state IS NULL OR jsonb_typeof(record_state) = 'object'),
    ADD CONSTRAINT flow_run_record_pair CHECK ((record_collection IS NULL) = (record_id IS NULL));

CREATE INDEX flow_run_record ON flow_run (tenant_id, record_collection, record_id)
    WHERE record_id IS NOT NULL;

CREATE INDEX flow_record_trigger ON flow (tenant_id, (trigger -> 'config' ->> 'collection'))
    WHERE active AND trigger ->> 'type' = 'record';

-- C5: a record run acts as the event's writer.
ALTER TABLE flow_run DROP CONSTRAINT flow_run_actor_source_check,
    ADD CONSTRAINT flow_run_actor_source_check
        CHECK (actor_source IN ('CALLER', 'RUN_AS', 'ORIGINAL', 'PARENT', 'WRITER'));
