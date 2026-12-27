-- Spec p2/11 (Durable transfer → One dead letter per refused event): a source re-publishes an event
-- until it has a receipt, and every copy is a new stream message. Keyed by stream position, a refused
-- event added a dead letter per interval without end. A dead letter is now identified by its
-- `fingerprint`, the SHA-256 of what was sent, and counts its `attempts`.
--
-- A row without a fingerprint keeps its stream position as its identity: a module delivery's (spec
-- p4/05 C16), and every row filed before this migration, which stays as it is.
ALTER TABLE event_dead_letter
    ADD COLUMN fingerprint bytea CHECK (octet_length(fingerprint) = 32),
    ADD COLUMN attempts integer NOT NULL DEFAULT 1,
    ADD COLUMN last_attempt_at timestamptz,
    DROP CONSTRAINT event_dead_letter_tenant_id_consumer_stream_stream_seq_key;
CREATE UNIQUE INDEX event_dead_letter_fingerprint ON event_dead_letter (tenant_id, consumer, fingerprint)
    WHERE fingerprint IS NOT NULL;
CREATE UNIQUE INDEX event_dead_letter_position ON event_dead_letter (tenant_id, consumer, stream, stream_seq)
    WHERE fingerprint IS NULL;

ALTER TABLE platform_event_dead_letter
    ADD COLUMN fingerprint bytea CHECK (octet_length(fingerprint) = 32),
    ADD COLUMN attempts integer NOT NULL DEFAULT 1,
    ADD COLUMN last_attempt_at timestamptz,
    DROP CONSTRAINT platform_event_dead_letter_consumer_stream_stream_seq_key;
CREATE UNIQUE INDEX platform_event_dead_letter_fingerprint ON platform_event_dead_letter (consumer, fingerprint)
    WHERE fingerprint IS NOT NULL;
