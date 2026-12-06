-- Kelta Next core schema 0123 (kn-dev spec p8/19 R12): a member's launches are capped by their
-- runs that are not final. The launch counts them under a per-user advisory lock; this index
-- keeps that count to the user's own active launches.
CREATE INDEX flow_run_active_launches ON flow_run (tenant_id, actor_id)
    WHERE actor_source = 'CALLER' AND NOT test AND parent_run_id IS NULL
      AND status IN ('QUEUED', 'RUNNING', 'WAITING');
