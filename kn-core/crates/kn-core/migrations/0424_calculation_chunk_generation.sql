-- A subject retry restarts the chunk walk. Older leased or queued jobs may finish after
-- the retry; only jobs for the current generation may settle subjects or advance counters.
-- Existing jobs have generation zero when their payload omits the new member.
ALTER TABLE calculation_run ADD COLUMN chunk_generation bigint NOT NULL DEFAULT 0 CHECK (chunk_generation >= 0);
