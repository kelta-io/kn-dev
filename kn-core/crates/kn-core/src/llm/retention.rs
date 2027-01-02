//! `core.llm-calls.retention` (kn-dev spec p10/12 R26): deletes `llm-calls` rows older than
//! `llm.calls.keep-days`, never one still `STARTED` (its answer may yet settle) or whose review a
//! live run waits for, and the `llm-recordings` older than the same window. It runs on the shared
//! engine ([`core_jobs::retention`]).

use core_jobs::aged_table;
use core_jobs::retention::{Keys, Log, Table};

/// The job type.
pub const RETENTION_TYPE: &str = "core.llm-calls.retention";

const TABLES: &[Table] = &[
    aged_table!(
        "llm_call",
        older "created_at",
        " AND t.status <> 'STARTED' AND (t.status <> 'PENDING_REVIEW' OR NOT EXISTS (SELECT 1 FROM flow_run r \
          WHERE r.tenant_id = t.tenant_id AND r.id = t.run_id AND r.status IN ('QUEUED', 'RUNNING', 'WAITING')))"
    ),
    aged_table!("llm_recording", older "created_at", ""),
];

/// Old model calls and recordings.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LlmCalls;

impl Log for LlmCalls {
    fn key(&self) -> &'static str {
        RETENTION_TYPE
    }

    fn keys(&self) -> Keys {
        Keys {
            max_age: "llm.calls.keep-days",
            max_age_default: 365,
            max_age_min: 1,
            dry_run: None,
        }
    }

    fn tables(&self) -> &[Table] {
        TABLES
    }
}
