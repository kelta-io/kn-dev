-- What the retention engine reads oldest first (src/reports/retention.rs, src/llm/retention.rs).
CREATE INDEX report_schedule_gone_old ON report_schedule_gone (tenant_id, created_at);
CREATE INDEX llm_call_old ON llm_call (tenant_id, created_at);
CREATE INDEX llm_recording_old ON llm_recording (tenant_id, created_at);
